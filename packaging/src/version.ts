/**
 * Sets Spul's version, which its crates and its npm packages share:
 *
 *     node packaging/src/version.ts 0.2.0 [--date 2027-02-01]
 *
 * It also gives CHANGELOG.md a section for the version, with what was under
 * `Unreleased` and today's date or the one given. A trial, 0.2.0-rc.1, leaves
 * the changelog as it is.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { released } from "./changelog.ts";
import { inLock, inManifest, isTrial } from "./releases.ts";

const { values, positionals } = parseArgs({ allowPositionals: true, options: { date: { type: "string" } } });
const [version, ...more] = positionals;
// Sweden writes dates as ISO 8601 does. This is the day it is here, not in UTC.
const date = values.date ?? new Date().toLocaleDateString("sv-SE");
if (version === undefined || more.length || !/^\d{4}-\d\d-\d\d$/.test(date)) {
  console.error("usage: node packaging/src/version.ts VERSION [--date YYYY-MM-DD]");
  process.exit(2);
}
const repo = resolve(import.meta.dirname, "../..");
const changes: [string, (text: string) => string][] = [
  ["Cargo.toml", (text) => inManifest(text, version)],
  ["Cargo.lock", (text) => inLock(text, version)],
  ...(isTrial(version) ? [] : [["CHANGELOG.md", (text: string) => released(text, version, date)] as [string, (text: string) => string]]),
];
const missing = changes.find(([file]) => !existsSync(join(repo, file)));
if (missing) {
  console.error(`There is no ${missing[0]}. It needs "## Unreleased", with what this version brings.`);
  process.exit(1);
}
// All of them before any is written, so that a mistake changes nothing.
const texts = changes.map(([file, change]) => [file, change(readFileSync(join(repo, file), "utf8"))] as const);
for (const [file, text] of texts) writeFileSync(join(repo, file), text);
console.log(`${texts.map(([file]) => file).join(", ")}: ${version}`);
