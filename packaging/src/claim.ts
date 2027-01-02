/**
 * Has npm know Spul's packages, and take them from the release workflow. A
 * maintainer runs it once, signed in to npm (packaging/README.md):
 *
 *     node packaging/src/claim.ts [--dry-run]
 *
 * It stops if Spul's repository has moved from the address in the root
 * Cargo.toml, since npm would trust the old one. It publishes an empty 0.0.0 of each package that npm does not know.
 */
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { addressOf } from "./packages.ts";
import { onNpm } from "./registry.ts";
import { claims, names } from "./releases.ts";

const { values } = parseArgs({ options: { "dry-run": { type: "boolean", default: false } } });
const address = addressOf(resolve(import.meta.dirname, "../.."));
// GitHub sends the old address of a repository on to the new one.
const answer = await fetch(address.replace("https://github.com/", "https://api.github.com/repos/"));
if (!answer.ok) throw new Error(`GitHub answered ${answer.status} about ${address}`);
const { html_url: now } = (await answer.json()) as { html_url: string };
if (now !== address) throw new Error(`The root Cargo.toml gives the address ${address}, and the repository is at ${now}. Put that right first.`);
const refused: string[] = [];
const dir = mkdtempSync(join(tmpdir(), "spul-claim-"));
try {
  for (const { name, args } of claims(await onNpm(names), address)) {
    const manifest = { name, version: "0.0.0", description: "Kept for Spul's first release", license: "Apache-2.0", repository: { type: "git", url: `git+${address}.git` } };
    writeFileSync(join(dir, "package.json"), `${JSON.stringify(manifest, null, 2)}\n`);
    writeFileSync(join(dir, "README.md"), `# ${name}\n\nKept for the first release of [Spul](${address}).\n`);
    const all = [...args, ...(values["dry-run"] ? ["--dry-run"] : [])];
    console.log(`\n${name}: npm ${all.join(" ")}`);
    // npm asks for the second factor here, and opens the browser for it.
    const { status } = spawnSync("npm", all, { cwd: dir, stdio: "inherit", shell: process.platform === "win32" });
    if (status === 0) continue;
    if (args[0] === "publish") throw new Error(`npm did not take ${name}. What came before it is done: start this again once it is put right.`);
    // It may have one from an earlier start of this, so the others go on.
    refused.push(name);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
if (refused.length) {
  console.error(`\nnpm added no trusted publisher to ${refused.join(", ")}. If npm says above that there is one already, that is fine, unless it expired.`);
  process.exitCode = 1;
}
