import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after, test } from "node:test";
import { cratesIn } from "../src/notices.ts";
import { addressOf, layOutSpul, layOutSystem, seleniumManager, versionOf } from "../src/packages.ts";
import { packageOf, systems } from "../src/systems.ts";

const root = resolve(import.meta.dirname, "../..");
const work = mkdtempSync(join(tmpdir(), "spul-packages-"));
after(() => rmSync(work, { recursive: true, force: true }));

function write(path: string, text: string): void {
  mkdirSync(resolve(path, ".."), { recursive: true });
  writeFileSync(path, text);
}

/** What a build leaves of this repository, as far as the packages go. */
function built(): string {
  const repo = join(work, "repo");
  for (const file of ["Cargo.toml", "LICENSE", "packaging/launcher/spul.js", "packaging/launcher/README.md"]) {
    write(join(repo, file), readFileSync(join(root, file), "utf8"));
  }
  for (const file of [
    "client/ts/dist/index.js",
    "client/ts/dist/index.d.ts",
    "liveview/dist/index.html",
    "liveview/dist/app.d.ts",
    "probe/node/dist/probe.js",
    "probe/python/src/spul_probe/__init__.py",
    "probe/python/src/spul_probe/__pycache__/x.pyc",
    "probe/ruby/lib/spul_probe.rb",
    "spul",
  ]) {
    write(join(repo, file), file);
  }
  return repo;
}

const repo = built();

test("@spul/test has the client and depends on every system's package at its own version", () => {
  const dir = join(work, "spul");
  const manifest = layOutSpul(repo, dir);
  const version = versionOf(root);
  assert.deepEqual([manifest.name, manifest.version], ["@spul/test", version]);
  // Without it npm refuses the first release of a scoped package.
  assert.deepEqual(manifest["publishConfig"], { access: "public" });
  // The system's package needs it too. See layOutSpul for why both name it.
  assert.deepEqual(manifest["dependencies"], { "@selenium/manager": seleniumManager });
  assert.deepEqual(manifest["optionalDependencies"], Object.fromEntries(systems.map((s) => [packageOf(s), version])));
  assert.deepEqual(manifest["repository"], { type: "git", url: `git+${addressOf(root)}.git` });
  assert.ok(readFileSync(join(dir, "README.md"), "utf8").includes(`[repository](${addressOf(root)})`));
  for (const file of ["bin/spul.js", "dist/index.js", "dist/index.d.ts", "LICENSE", "README.md"]) {
    assert.ok(existsSync(join(dir, file)), file);
  }
});

test("a system's package has the program and what it looks for beside itself", () => {
  const dir = join(work, "windows");
  const windows = systems.find((s) => s.os === "win32")!;
  const manifest = layOutSystem(repo, dir, windows, join(repo, "spul"), "notices");
  assert.deepEqual([manifest["os"], manifest["cpu"]], [["win32"], ["x64", "arm64"]]);
  for (const file of [
    "bin/spul.exe",
    "lib/liveview/dist/index.html",
    "lib/probe/node/dist/probe.js",
    "lib/probe/python/src/spul_probe/__init__.py",
    "lib/probe/ruby/lib/spul_probe.rb",
    "THIRD-PARTY-NOTICES.txt",
  ]) {
    assert.ok(existsSync(join(dir, file)), file);
  }
  assert.ok(!existsSync(join(dir, "lib/liveview/dist/app.d.ts")));
  // Where the program looks for the probes.
  const slice = readFileSync(join(root, "crates/spul-engine/src/slice.rs"), "utf8");
  const looked = [...slice.matchAll(/"(probe\/[^"]+)"/g)].map(([, path]) => path!);
  assert.equal(looked.length, 3);
  for (const path of looked) assert.ok(existsSync(join(dir, "lib", path)), path);
  assert.ok(!existsSync(join(dir, "lib/probe/python/src/spul_probe/__pycache__")));
});

test("the launcher knows the package of every system there is one for", () => {
  const launcher = readFileSync(join(root, "packaging/launcher/spul.js"), "utf8");
  const listed = [...launcher.matchAll(/^ {2}"([^"]+)": "([^"]+)",$/gm)].map(([, system, name]) => [system, name]);
  const expected = systems.flatMap((s) => s.cpu.map((cpu) => [`${s.os}-${cpu}`, packageOf(s)]));
  assert.deepEqual(listed.sort(), expected.sort());
});

test("the notices are for what the program is built with, and not for its tests or its own crates", () => {
  const crate = (name: string, source: string | null = "registry") => ({ id: name, name, version: "1.0.0", license: "MIT", source, manifest_path: "" });
  const dep = (pkg: string, kind: string | null = null) => ({ pkg, dep_kinds: [{ kind }] });
  const metadata = {
    packages: [crate("spul", null), crate("spul-engine", null), crate("serde"), crate("tempfile"), crate("cc"), crate("unused")],
    resolve: {
      nodes: [
        { id: "spul", deps: [dep("spul-engine"), dep("tempfile", "dev")] },
        { id: "spul-engine", deps: [dep("serde"), dep("cc", "build")] },
      ],
    },
  };
  assert.deepEqual(cratesIn(metadata, "spul").map((c) => c.name), ["serde"]);
});
