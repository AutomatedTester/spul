/**
 * Lays out the packages. `@spul/test` has the client, which tests import, and a
 * launcher. It depends on one package for each system, of which npm installs
 * the one that fits. That has the program and, in `lib`, what the program
 * looks for beside itself (crates/spul-engine/src/home.rs): the service
 * probes and the live view, each at its place in this repository.
 */
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { type System, packageOf, programOf, systems } from "./systems.ts";

/** The package people install. npm has names too close to `spul` to allow
 * that one. The command it gives is `spul`. */
export const main = "@spul/test";

/** Kept to one version, since Spul reads what it prints. */
export const seleniumManager = "4.55.0";

export interface Manifest {
  name: string;
  version: string;
  [field: string]: unknown;
}

/** What all of Spul's crates have in common, such as `version`. */
function shared(repo: string, field: string): string {
  const cargo = readFileSync(join(repo, "Cargo.toml"), "utf8");
  const value = new RegExp(`^\\[workspace\\.package\\][^[]*?^${field} = "([^"]+)"`, "ms").exec(cargo)?.[1];
  if (value === undefined) throw new Error(`Cargo.toml has no ${field} in [workspace.package]`);
  return value;
}

/** Spul's version: the one its crates have. */
export const versionOf = (repo: string): string => shared(repo, "version");

/** The address of Spul's repository, from the same place. */
export const addressOf = (repo: string): string => shared(repo, "repository");

/** What every package says of itself. */
function about(repo: string): Record<string, unknown> {
  const address = addressOf(repo);
  return {
    license: "Apache-2.0",
    author: "David Burns",
    homepage: `${address}#readme`,
    repository: { type: "git", url: `git+${address}.git` },
    bugs: `${address}/issues`,
    // npm takes a scoped package for a private one otherwise.
    publishConfig: { access: "public" },
  };
}

/** Copies a directory of the repository to the same place below `to`. */
function take(repo: string, to: string, dir: string, keep: (file: string) => boolean = () => true): void {
  const from = join(repo, dir);
  if (!existsSync(from)) throw new Error(`${dir} is not there: run npm run build -w client/ts -w probe/node -w liveview`);
  cpSync(from, join(to, dir), {
    recursive: true,
    filter: (file) => basename(file) !== "__pycache__" && keep(file),
  });
}

function writeManifest(dir: string, manifest: Manifest): Manifest {
  writeFileSync(join(dir, "package.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  return manifest;
}

/** Makes the package people install in `dir`. */
export function layOutSpul(repo: string, dir: string): Manifest {
  const version = versionOf(repo);
  mkdirSync(join(dir, "bin"), { recursive: true });
  const launcher = join(repo, "packaging/launcher");
  copyFileSync(join(launcher, "spul.js"), join(dir, "bin/spul.js"));
  const readme = readFileSync(join(launcher, "README.md"), "utf8");
  writeFileSync(join(dir, "README.md"), readme.replaceAll("{{repository}}", addressOf(repo)));
  copyFileSync(join(repo, "LICENSE"), join(dir, "LICENSE"));
  take(join(repo, "client/ts"), dir, "dist");
  return writeManifest(dir, {
    name: main,
    version,
    description: "One tool for building and testing web apps",
    keywords: ["testing", "browser", "webdriver", "bidi", "e2e"],
    ...about(repo),
    type: "module",
    bin: { spul: "bin/spul.js" },
    exports: { ".": { types: "./dist/index.d.ts", default: "./dist/index.js" }, "./package.json": "./package.json" },
    engines: { node: ">=22.18" },
    // The system's package is what uses it. But all of what an optional package
    // needs is optional too, and pnpm at times leaves it out: when it first
    // meets it below the package of another system, which it skips.
    dependencies: { "@selenium/manager": seleniumManager },
    optionalDependencies: Object.fromEntries(systems.map((system) => [packageOf(system), version])),
  });
}

/** Makes the package for `system` in `dir`, around the program at `program`. */
export function layOutSystem(repo: string, dir: string, system: System, program: string, notices: string): Manifest {
  const bin = join(dir, "bin");
  const lib = join(dir, "lib");
  mkdirSync(bin, { recursive: true });
  copyFileSync(program, join(bin, programOf(system)));
  // What carried it here, such as a workflow's artifact, may not keep this.
  chmodSync(join(bin, programOf(system)), 0o755);
  const runs = (file: string) => !file.endsWith(".d.ts");
  take(repo, lib, "liveview/dist", runs);
  take(repo, lib, "probe/node/dist", runs);
  // Says that these are ES modules, which the program's own package does not.
  writeFileSync(join(lib, "probe/node/package.json"), `${JSON.stringify({ type: "module" })}\n`);
  writeFileSync(join(lib, "liveview/package.json"), `${JSON.stringify({ type: "module" })}\n`);
  take(repo, lib, "probe/python/src");
  take(repo, lib, "probe/ruby/lib");
  copyFileSync(join(repo, "LICENSE"), join(dir, "LICENSE"));
  writeFileSync(join(dir, "THIRD-PARTY-NOTICES.txt"), notices);
  writeFileSync(
    join(dir, "README.md"),
    `# ${packageOf(system)}\n\nThe program of [${main}](https://www.npmjs.com/package/${main}) for ${system.os} on ${system.cpu.join(" and ")}. Install \`${main}\`, which brings this.\n`,
  );
  return writeManifest(dir, {
    name: packageOf(system),
    version: versionOf(repo),
    description: `Spul's program for ${system.os} on ${system.cpu.join(" and ")}`,
    ...about(repo),
    os: [system.os],
    cpu: system.cpu,
    ...(system.libc ? { libc: system.libc } : {}),
    // Yarn would otherwise leave it in an archive, where it cannot run.
    preferUnplugged: true,
    dependencies: { "@selenium/manager": seleniumManager },
  });
}
