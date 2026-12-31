import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { events, FAILED, INTRO, LINE, liveFiles, PARTING, PASSED, pictures, steps, TEST, VIEW, viewOf } from "../src/lib/demo.ts";
import { ROOT } from "../src/lib/repository.ts";
import { attributes, decoded, DIST, files, read } from "./pages.ts";

const page = read("demo/index.html");
const shown = decoded(page.replace(/<[^>]+>/g, "")).replace(/\s+/g, " ");
const markdown = read("demo/index.md");
const run = (name: string) => JSON.parse(read(`demo/live/timelines/${name}/run.json`)) as { id: string; outcome: string; test: string; nondeterminism: string[] };

test("the demo is one test that passed and then failed, in runs that Spul controlled", () => {
  const [passed, failed] = [run(PASSED), run(FAILED)];
  assert.deepEqual([passed.id, passed.outcome, failed.id, failed.outcome], [PASSED, "pass", FAILED, "fail"]);
  assert.equal(passed.test, failed.test);
  assert.deepEqual([...passed.nondeterminism, ...failed.nondeterminism], []);
});

test("the demo is the failure that the home page tells", () => {
  assert.match(LINE, /because service:cart's POST http:\/\/pricing\/quote: .*because service:pricing's query SELECT .* FROM discount_tiers .*: rows is 2, was 1$/);
  assert.deepEqual(pictures.map(({ shows }) => shows), ["Total £27.36", "Total £25.92"]);
});

test("the page and its Markdown tell the same run", () => {
  for (const { who, says } of steps) {
    assert.ok(shown.includes(`${who} ${says}`), `the page does not say "${says}"`);
    assert.ok(markdown.includes(`${who} ${says}`), `the Markdown does not say "${says}"`);
  }
  assert.ok(shown.includes(PARTING) && markdown.includes(PARTING));
  assert.ok(shown.includes(INTRO[0]!) && markdown.includes(INTRO[0]!));
  assert.ok(markdown.includes(TEST));
  assert.ok(markdown.includes(LINE));
});

test("each address in the live view names an event that is there", () => {
  const known = new Map([FAILED, PASSED].map((name) => [name, new Set(events(name).map(({ seq }) => seq))]));
  const links = [...attributes(page, "a|iframe", "href"), ...attributes(page, "iframe", "src")].filter((url) => url.startsWith(VIEW));
  for (const { event } of steps) assert.ok(links.includes(viewOf(FAILED, event)), `no link to event ${event}`);
  for (const link of links) {
    const at = new URLSearchParams(link.split("#")[1]);
    assert.ok(known.get(at.get("run") ?? "")?.has(Number(at.get("event"))), `${link} names nothing`);
  }
});

test("the site serves the live view as it is built, with every byte of the runs", () => {
  const served = liveFiles();
  assert.ok(served.has("app.js") && !served.has("server.js"));
  for (const [file, from] of served) assert.deepEqual(readFileSync(join(DIST, "demo", "live", file)), readFileSync(from), file);
  const named = new Set([FAILED, PASSED].flatMap((name) => [...read(`demo/live/timelines/${name}/events.jsonl`).matchAll(/sha256:([0-9a-f]{64})/g)].map(([, hash]) => hash!)));
  for (const hash of named) {
    assert.ok(files.includes(`demo/live/timelines/blobs/${hash}`), `${hash} is not there`);
    assert.equal(createHash("sha256").update(readFileSync(join(DIST, "demo/live/timelines/blobs", hash))).digest("hex"), hash);
  }
});

test("nothing of the machine that recorded the runs is in them", () => {
  for (const file of files.filter((name) => /^demo\/live\/timelines\/.*\.jsonl?$/.test(name))) {
    assert.doesNotMatch(read(file), /\/(home|Users|tmp|root)\/|127\.0\.0\.1|localhost/, file);
  }
});

test("the test on the page is the one that was recorded", () => {
  assert.ok(readFileSync(join(ROOT, "site/demo/record.ts"), "utf8").includes(TEST.split("\n").map((line) => `    ${line}`).join("\n")));
});
