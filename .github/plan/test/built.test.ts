import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const BUILT = fileURLToPath(new URL("../../actions/setup/built.sh", import.meta.url));
// Only Linux jobs take what an earlier one built.
const skip = process.platform === "linux" ? false : "only Linux jobs run it";

/** What cargo compiles in a new checkout of `change`, at the path where `base` was built and with its crates taken. */
function compiled(change: Record<string, string>): string[] {
  const dir = mkdtempSync(join(tmpdir(), "spul-built-test-"));
  try {
    const repo = join(dir, "repo");
    const kept = join(dir, "kept");
    const run = (command: string, ...args: string[]) =>
      execFileSync(command, args, { cwd: repo, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, CARGO_TARGET_DIR: "target", CARGO_TERM_COLOR: "never" } });
    const git = (...args: string[]) => run("git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", ...args);
    const write = (files: Record<string, string>) => {
      for (const [name, text] of Object.entries(files)) {
        mkdirSync(dirname(join(repo, name)), { recursive: true });
        writeFileSync(join(repo, name), text);
      }
      git("add", "--all");
      git("commit", "--quiet", "--allow-empty", "-m", "change");
    };
    const build = () => run("bash", "-c", "cargo build --offline 2>&1");
    mkdirSync(repo);
    git("init", "--quiet");
    write({
      ".gitignore": "/target\n/Cargo.lock\n",
      "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n',
      "crates/spul-a/Cargo.toml": '[package]\nname = "spul-a"\nversion = "0.1.0"\nedition = "2021"\n',
      // As spul-skills does, whose sources are in a directory of their own.
      "crates/spul-a/build.rs": 'fn main() { println!("cargo:rerun-if-changed=../../skills"); }\n',
      "crates/spul-a/src/lib.rs": "pub fn a() -> u8 { 1 }\n",
      "crates/spul-b/Cargo.toml": '[package]\nname = "spul-b"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nspul-a = { path = "../spul-a" }\n',
      "crates/spul-b/src/lib.rs": "pub fn b() -> u8 { spul_a::a() }\n",
      "skills/one/SKILL.md": "one\n",
    });
    assert.match(build(), /Compiling spul-a/);
    run("bash", BUILT, "keep", kept);
    write(change);
    // A checkout gives each file the time it was made.
    run("bash", "-c", "rm -rf target && git ls-files -z | xargs -0 rm && find . -mindepth 1 -maxdepth 1 -not -name .git -exec rm -rf {} + && git checkout --quiet -- .");
    run("bash", BUILT, "take", kept);
    return [...build().matchAll(/Compiling (\S+)/g)].map((m) => m[1]!).sort();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("a job compiles nothing again that an earlier job of its run built", { skip }, () => {
  assert.deepEqual(compiled({}), []);
});

test("what was built from other code is not taken", { skip }, () => {
  // Cargo goes by the files' times, and would take it for this code's.
  assert.deepEqual(compiled({ "crates/spul-a/src/lib.rs": "pub fn a() -> u8 { 2 }\n" }), ["spul-a", "spul-b"]);
});
