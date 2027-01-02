// The probes ship to the daemon as generated/<name>.js: src/<name>.ts and
// what it imports (the tree probe uses the Selenium atoms) bundled into one
// plain script that the daemon embeds and injects over WebDriver BiDi.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { ATOMS_FIXES, bundle, fixed } from "../scripts/bundle.ts";

test("generated/tree.js is up to date (npm run bundle -w probe/web)", async () => {
  const committed = readFileSync(new URL("../generated/tree.js", import.meta.url), "utf8");
  assert.equal(committed, await bundle());
});

test("the bundle is one plain script that defines __spulTree", async () => {
  const out = await bundle();
  assert.doesNotMatch(out, /^\s*(import|export)\s/m);
  assert.match(out, /var __spulTree\b/);
  // It evaluates as a function body without a DOM, and only touches the DOM
  // when the probe starts.
  const probe = new Function(`${out}\nreturn __spulTree;`)() as Record<string, unknown>;
  assert.equal(typeof probe["createTreeProbe"], "function");
});

test("the bundle carries the Selenium atoms' accessibility snapshot", async () => {
  const out = await bundle();
  assert.match(out, /accessibility/i);
  assert.match(readFileSync(new URL("../src/tree.ts", import.meta.url), "utf8"), /@selenium\/atoms/);
});

test("the bundle carries the atoms' licence notice", async () => {
  const out = await bundle();
  assert.match(out, /Software Freedom Conservancy/);
  assert.match(out, /Apache License, Version 2\.0/);
});

test("a fix for the atoms that no longer fits stops the bundle, and names the bug", () => {
  for (const fix of ATOMS_FIXES) {
    assert.throws(() => fixed("function computeName() {}", fix), (error: Error) => error.message.includes(fix.bug));
    const fits = fix.edits.map(({ from }) => from).join("");
    fixed(fits, fix);
    for (const { from } of fix.edits) {
      assert.throws(() => fixed(fits.replace(from, ""), fix), /no longer fits/);
      assert.throws(() => fixed(fits + from, fix), /no longer fits/);
    }
  }
});

test("a fix for a file that the atoms no longer have stops the bundle too", async () => {
  const moved = ATOMS_FIXES.map((fix) => ({ ...fix, file: "core/moved.js" }));
  await assert.rejects(bundle("tree", moved), /core\/moved\.js no longer fits/);
  await bundle("idle", moved);
});

test("generated/idle.js is up to date (npm run bundle -w probe/web)", async () => {
  const committed = readFileSync(new URL("../generated/idle.js", import.meta.url), "utf8");
  assert.equal(committed, await bundle("idle"));
});

test("the idle probe's bundle is one plain script that defines __spulIdle", async () => {
  const out = await bundle("idle");
  assert.doesNotMatch(out, /^\s*(import|export)\s/m);
  const probe = new Function(`${out}\nreturn __spulIdle;`)() as Record<string, unknown>;
  assert.equal(typeof probe["startIdle"], "function");
});

test("generated/clock.js is up to date (npm run bundle -w probe/web)", async () => {
  const committed = readFileSync(new URL("../generated/clock.js", import.meta.url), "utf8");
  assert.equal(committed, await bundle("clock"));
});

test("the clock probe's bundle is one plain script that defines __spulClock", async () => {
  const out = await bundle("clock");
  assert.doesNotMatch(out, /^\s*(import|export)\s/m);
  const probe = new Function(`${out}\nreturn __spulClock;`)() as Record<string, unknown>;
  assert.equal(typeof probe["installClock"], "function");
});
