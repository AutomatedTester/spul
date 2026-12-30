/**
 * Makes the npm packages from what is built, as files. It publishes nothing.
 *
 *     node src/pack.ts --out DIR --program linux-x64=PATH [--program ...]
 *
 * `--program` gives the `spul` built for a system (src/systems.ts). Only
 * those systems get a package.
 */
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { noticesFor } from "./notices.ts";
import { type Manifest, layOutSpul, layOutSystem } from "./packages.ts";
import { systems } from "./systems.ts";

const repo = resolve(import.meta.dirname, "../..");
const { values } = parseArgs({
  options: { out: { type: "string" }, program: { type: "string", multiple: true, default: [] } },
});
if (values.out === undefined || values.program.length === 0) {
  console.error("usage: node src/pack.ts --out DIR --program SYSTEM=PATH [--program ...]");
  process.exit(2);
}
const out = resolve(values.out);
mkdirSync(out, { recursive: true });
const work = mkdtempSync(join(tmpdir(), "spul-pack-"));

/** Packs what `layOut` puts in a new directory. */
function pack(name: string, layOut: (dir: string) => Manifest): void {
  const dir = join(work, name);
  mkdirSync(dir);
  const manifest = layOut(dir);
  const args = ["pack", "--json", "--pack-destination", out];
  const { stdout, stderr, status } = spawnSync("npm", args, { cwd: dir, encoding: "utf8", shell: process.platform === "win32" });
  if (status !== 0) throw new Error(`npm pack of ${manifest.name}: ${stderr}`);
  const [{ filename, unpackedSize }] = JSON.parse(stdout) as [{ filename: string; unpackedSize: number }];
  const mb = (bytes: number) => `${(bytes / 1e6).toFixed(1)} MB`;
  console.log(`${filename}: ${mb(statSync(join(out, filename)).size)}, ${mb(unpackedSize)} installed`);
}

try {
  for (const given of values.program) {
    const [name, program] = given.split(/=(.*)/s);
    const system = systems.find((s) => s.name === name);
    if (!system || !program) throw new Error(`--program ${given}: not one of ${systems.map((s) => `${s.name}=PATH`).join(", ")}`);
    pack(system.name, (dir) => layOutSystem(repo, dir, system, resolve(program), noticesFor(repo, system.target)));
  }
  pack("test", (dir) => layOutSpul(repo, dir));
} finally {
  rmSync(work, { recursive: true, force: true });
}
