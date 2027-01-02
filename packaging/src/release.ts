/**
 * Hands a release's packages to npm, for .github/workflows/release.yml.
 *
 *     node packaging/src/release.ts ready [--rehearse]
 *     node packaging/src/release.ts stage --packages DIR [--rehearse]
 *     node packaging/src/release.ts notes
 *
 * `ready` says what is in the way of a release, and fails if anything is.
 * `stage` has npm keep the packages aside, where nobody can install them until
 * a maintainer approves each with a second factor. `--rehearse` changes nothing
 * on npm: `ready` then only warns, and `stage` has npm do all but send them.
 * `notes` prints the version's section of CHANGELOG.md, as GitHub shows it right.
 */
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { sectionOf, unwrapped } from "./changelog.ts";
import { addressOf, main, versionOf } from "./packages.ts";
import { integrityOf, manifestIn, onNpm } from "./registry.ts";
import { left, names, obstacles, ordered, tagOf } from "./releases.ts";

const repo = resolve(import.meta.dirname, "../..");
const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { packages: { type: "string" }, rehearse: { type: "boolean", default: false } },
});
const version = versionOf(repo);
const changelogAt = join(repo, "CHANGELOG.md");
const changelog = existsSync(changelogAt) ? readFileSync(changelogAt, "utf8") : "";

/** Shows `text` on the run's page too. */
function say(text: string): void {
  console.log(text);
  if (process.env["GITHUB_STEP_SUMMARY"]) appendFileSync(process.env["GITHUB_STEP_SUMMARY"], `${text}\n`);
}

async function ready(): Promise<void> {
  if (process.env["GITHUB_OUTPUT"]) appendFileSync(process.env["GITHUB_OUTPUT"], `version=${version}\n`);
  const found = await onNpm(names);
  const { GITHUB_REPOSITORY: repository = "", GITHUB_REF: ref = "" } = process.env;
  const said = obstacles({ version, address: addressOf(repo), repository, ref, changelog, found });
  say(`Spul ${version}, which npm will call \`${tagOf(version)}\`.\n`);
  if (!said.length) say("Nothing is in the way of this release.");
  else say(`In the way of this release:\n\n${said.map((s) => `- ${s}`).join("\n")}`);
  for (const s of said) console.log(`::${values.rehearse ? "warning" : "error"}::${s}`);
  if (said.length && !values.rehearse) process.exitCode = 1;
}

async function stage(from: string): Promise<void> {
  const dir = resolve(from);
  const files = readdirSync(dir).filter((f) => f.endsWith(".tgz"));
  const packed = ordered(files.map((file) => ({ file, integrity: integrityOf(readFileSync(join(dir, file))), manifest: manifestIn(dir, file) })), version);
  const sent: string[] = [];
  for (const { file, manifest } of left(packed, await onNpm(names))) {
    const args = ["stage", "publish", `./${file}`, "--tag", tagOf(version), ...(values.rehearse ? ["--dry-run"] : [])];
    console.log(`npm ${args.join(" ")}`);
    const { status } = spawnSync("npm", args, { cwd: dir, stdio: "inherit", shell: process.platform === "win32" });
    if (status !== 0) {
      throw new Error(`npm did not take ${manifest.name}. Look under Staged Packages on npmjs.com for what this run or an earlier one left there of ${version}, and reject that before you run the failed job again.`);
    }
    sent.push(manifest.name);
  }
  if (values.rehearse) return say(`npm would take ${sent.join(", ")} at ${version}. None was sent.`);
  say(`Waiting for a maintainer on npmjs.com, under Staged Packages:\n\n${sent.map((name) => `- ${name} ${version}`).join("\n")}\n\nApprove none before all ${names.length} are there, and \`${main}\` last, since it needs the others.`);
}

const [command] = positionals;
if (command === "ready") await ready();
else if (command === "stage" && values.packages !== undefined) await stage(values.packages);
else if (command === "notes") {
  const notes = sectionOf(changelog, version);
  if (!notes) throw new Error(`CHANGELOG.md has nothing for ${version}`);
  console.log(unwrapped(notes));
} else {
  console.error("usage: node packaging/src/release.ts ready|stage|notes [--packages DIR] [--rehearse]");
  process.exitCode = 2;
}
