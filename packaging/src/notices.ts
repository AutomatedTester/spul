/** The licences of what is built into Spul's program. */
import { spawnSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";

interface Metadata {
  packages: { id: string; name: string; version: string; license: string | null; source: string | null; manifest_path: string }[];
  resolve: { nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[] };
}

/** The crates from elsewhere that the crate `root` is built with: not those
 * that only its tests or build scripts use. */
export function cratesIn(metadata: Metadata, root: string): Metadata["packages"] {
  const packages = new Map(metadata.packages.map((p) => [p.id, p]));
  const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
  const start = metadata.packages.find((p) => p.name === root && p.source === null);
  if (!start) throw new Error(`cargo metadata has no crate ${root}`);
  const seen = new Set([start.id]);
  for (const id of seen) {
    for (const dep of nodes.get(id)?.deps ?? []) {
      if (dep.dep_kinds.some((k) => k.kind === null)) seen.add(dep.pkg);
    }
  }
  return [...seen]
    .map((id) => packages.get(id)!)
    .filter((p) => p.source !== null)
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

/** The notices for the program built for `target`. */
export function noticesFor(repo: string, target: string): string {
  const args = ["metadata", "--format-version=1", "--locked", `--filter-platform=${target}`];
  const { stdout, stderr, status } = spawnSync("cargo", args, { cwd: repo, encoding: "utf8", maxBuffer: 1 << 28 });
  if (status !== 0) throw new Error(`cargo metadata: ${stderr}`);
  // Many have the same text, which is given once, after all that have it.
  const having = new Map<string, string[]>();
  for (const crate of cratesIn(JSON.parse(stdout) as Metadata, "spul")) {
    const dir = dirname(crate.manifest_path);
    const files = readdirSync(dir).filter((f) => /^(licen[sc]e|copying|notice|copyright|unlicense)/i.test(f)).sort();
    const texts = files.map((f) => {
      try {
        return readFileSync(join(dir, f), "utf8").trim();
      } catch {
        return ""; // A directory.
      }
    });
    const name = `${crate.name} ${crate.version} (${crate.license ?? "see its licence"})`;
    // A crate with no such file is still named, with the licence it says.
    for (const text of texts.some(Boolean) ? texts.filter(Boolean) : [""]) having.set(text, [...(having.get(text) ?? []), name]);
  }
  const parts = [...having].map(([text, names]) => [names.join("\n"), text].filter(Boolean).join("\n\n"));
  parts.push(`Selenium atoms\n\n${readFileSync(join(repo, "probe/web/LICENSE.selenium-atoms"), "utf8").trim()}`);
  const line = `\n\n${"-".repeat(78)}\n\n`;
  return `Spul's program contains the following.${line}${parts.join(line)}\n`;
}
