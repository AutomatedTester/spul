import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { released, sectionOf, unwrapped } from "../src/changelog.ts";
import { type Found, type Packed, claims, inLock, inManifest, left, obstacles, ordered, publisher, tagOf } from "../src/releases.ts";
import { packageOf, systems } from "../src/systems.ts";

const changelog = `# Changelog

What changed.

## Unreleased

### Added

- A way in.

## 0.1.0 (2027-01-11)

The first release.
`;

test("a release's section of the changelog ends where the next begins", () => {
  assert.equal(sectionOf(changelog, "Unreleased"), "### Added\n\n- A way in.");
  assert.equal(sectionOf(changelog, "0.1.0"), "The first release.");
  // Neither a part of a version nor what a dot would match in a pattern.
  for (const version of ["0.1", "0.1.0-rc.1", "0x1.0", "0.2.0"]) assert.equal(sectionOf(changelog, version), undefined);
});

test("a release takes what was under Unreleased, and leaves that empty", () => {
  const after = released(changelog, "0.2.0", "2027-02-01");
  assert.equal(sectionOf(after, "0.2.0"), "### Added\n\n- A way in.");
  assert.equal(sectionOf(after, "Unreleased"), "");
  assert.ok(after.includes("## Unreleased\n\n## 0.2.0 (2027-02-01)\n\n### Added"));
  assert.ok(after.endsWith("## 0.1.0 (2027-01-11)\n\nThe first release.\n"));
  assert.throws(() => released(after, "0.3.0", "2027-03-01"), /nothing under "## Unreleased"/);
  assert.throws(() => released(changelog, "0.1.0", "2027-02-01"), /has a section for 0\.1\.0/);
});

test("a release's notes on GitHub have no line breaks but those that Markdown has", () => {
  const wrapped = "First [a\nlink](https://x.test)\ngoes on.\n\n### Added\n\n- One\n  thing.\n- Another.\n  - Inside\n    it.\n1. Last.\n\n```sh\na\nb\n```\n\nEnd\nit.";
  const whole = "First [a link](https://x.test) goes on.\n\n### Added\n\n- One thing.\n- Another.\n  - Inside it.\n1. Last.\n\n```sh\na\nb\n```\n\nEnd it.";
  assert.equal(unwrapped(wrapped), whole);
});

test("a new version is Spul's crates' alone", () => {
  const manifest = '[workspace.package]\nversion = "0.1.0"\nedition = "2021"\n\n[workspace.dependencies]\nother = { version = "0.1.0" }\n';
  assert.equal(inManifest(manifest, "0.1.0-rc.1"), manifest.replace('version = "0.1.0"', 'version = "0.1.0-rc.1"'));
  const crate = (name: string, rest = "") => `[[package]]\nname = "${name}"\nversion = "0.1.0"\n${rest}dependencies = [\n "serde",\n]\n`;
  const fetched = crate("other", 'source = "registry+https://github.com/rust-lang/crates.io-index"\n');
  const lock = (version: string) => ["version = 4\n", crate("spul").replace("0.1.0", version), fetched, crate("spul-engine").replace("0.1.0", version)].join("\n");
  assert.equal(inLock(lock("0.1.0"), "0.2.0"), lock("0.2.0"));
  for (const bad of ["v0.2.0", "0.2", "0.2.0-beta", "0.2.0-rc.01", "0.2.0\n"]) assert.throws(() => inManifest(manifest, bad), /not a version/);
});

const address = "https://github.com/spul-dev/spul";
const packed = (name: string, version = "0.1.0", at = address): Packed => ({
  file: `${name}.tgz`,
  integrity: `sha512-${createHash("sha512").update(name).digest("base64")}`,
  manifest: { name, version, repository: { type: "git", url: `git+${at}.git` } },
});
const names = [...systems.map(packageOf), "@spul/test"];
const all = names.map((name) => packed(name));

test("@spul/test goes last, since it needs the others", () => {
  assert.deepEqual(ordered([all.at(-1)!, ...all.slice(0, -1)], "0.1.0").map((p) => p.manifest.name), names);
});

test("a release has every package, once, at its version", () => {
  assert.throws(() => ordered(all.slice(1), "0.1.0"), /@spul\/darwin-arm64 is missing/);
  assert.throws(() => ordered([...all, packed("@spul/other")], "0.1.0"), /@spul\/other is not one of/);
  assert.throws(() => ordered([...all, all[0]!], "0.1.0"), /@spul\/darwin-arm64 is there twice/);
  assert.throws(() => ordered([...all.slice(0, -1), packed("@spul/test", "0.2.0")], "0.1.0"), /@spul\/test is 0\.2\.0, not 0\.1\.0/);
});

test("a trial does not become what npm installs when no version is named", () => {
  assert.deepEqual(["0.1.0-rc.1", "0.1.0"].map(tagOf), ["next", "latest"]);
});

const ready = { version: "0.1.0", address, repository: "spul-dev/spul", ref: "refs/heads/trunk", changelog, found: new Map<string, Found>(names.map((name) => [name, { "0.0.0-stage": "sha512-x" }])) };

test("nothing is in the way of a release that is ready", () => {
  assert.deepEqual(obstacles(ready), []);
  assert.deepEqual(obstacles({ ...ready, version: "0.1.0-rc.1", changelog: "" }), [], "a trial needs no section");
});

test("says all that is in the way of a release", () => {
  const found = new Map<string, Found>([...ready.found, ["@spul/test", undefined]]);
  const said = obstacles({ ...ready, changelog: "## Unreleased\n\nMore\n", repository: "someone/spul", ref: "refs/heads/mine", found });
  assert.equal(said.length, 4);
  for (const part of [/CHANGELOG\.md has no section "## 0\.1\.0 \(date\)"/, /someone\/spul/, /refs\/heads\/mine/, /@spul\/test/]) {
    assert.ok(said.some((s) => part.test(s)), String(part));
  }
  const has = new Map<string, Found>([...ready.found, ["@spul/linux-x64", { "0.1.0": "sha512-x" }]]);
  assert.match(obstacles({ ...ready, found: has }).join(), /npm has @spul\/linux-x64 0\.1\.0 already/);
  const empty = obstacles({ ...ready, changelog: "## 0.1.0 (2027-01-11)\n" });
  assert.match(empty.join(), /nothing under/);
});

test("a run that is started again leaves out what npm has, if it is the same", () => {
  const has = (integrity: string) => new Map<string, Found>([...ready.found, ["@spul/linux-x64", { "0.1.0": integrity }]]);
  const same = packed("@spul/linux-x64").integrity;
  assert.deepEqual(left(all, has(same)).map((p) => p.manifest.name), names.filter((n) => n !== "@spul/linux-x64"));
  assert.throws(() => left(all, has("sha512-other")), /npm has another @spul\/linux-x64 0\.1\.0/);
});

test("takes the names npm does not know, and then lets the workflow stage all of them", () => {
  const found = new Map<string, Found>([...ready.found, ["@spul/test", undefined]]);
  const [name, ...trust] = claims(found, address);
  assert.deepEqual(name, { name: "@spul/test", args: ["publish", "--access", "public"] });
  assert.deepEqual(trust.map((t) => t.name), names);
  for (const { name, args } of trust) {
    assert.equal(args.join(" "), `trust github ${name} --file release.yml --repository spul-dev/spul --environment npm --allow-stage-publish --yes`);
  }
});

test("npm is told the workflow's file and environment as they are", () => {
  const workflow = readFileSync(join(resolve(import.meta.dirname, "../.."), ".github/workflows", publisher.file), "utf8");
  assert.match(workflow, new RegExp(`^    environment: ${publisher.environment}$`, "m"));
});
