import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const SIDES = fileURLToPath(new URL("../../actions/speed-checkouts/sides.sh", import.meta.url));
// Only Linux jobs compare speeds.
const skip = process.platform === "linux" ? false : "only Linux jobs run it";

test("each side of a comparison gets the spul of its own commit, wherever they were built", { skip }, () => {
  const dir = mkdtempSync(join(tmpdir(), "spul-sides-test-"));
  try {
    const repo = join(dir, "repo");
    const run = (command: string, ...args: string[]) =>
      execFileSync(command, args, { cwd: repo, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, CARGO_TARGET_DIR: undefined, CARGO_NET_OFFLINE: "true" } });
    const git = (...args: string[]) => run("git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", ...args);
    const says = (what: string) => {
      const files: Record<string, string> = { "crates/spul/src/main.rs": `fn main() { println!("${what}"); }\n` };
      for (const name of ["spul", "spul-bench"]) files[`crates/${name}/Cargo.toml`] = `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n`;
      files["crates/spul-bench/src/main.rs"] = 'fn main() { println!("bench"); }\n';
      files["Cargo.toml"] = '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n';
      files[".gitignore"] = "/target\n/Cargo.lock\nnode_modules\n";
      files["package.json"] = '{ "name": "t", "version": "1.0.0" }\n';
      files["package-lock.json"] = '{ "name": "t", "version": "1.0.0", "lockfileVersion": 3, "packages": { "": { "name": "t", "version": "1.0.0" } } }\n';
      for (const [name, text] of Object.entries(files)) {
        mkdirSync(dirname(join(repo, name)), { recursive: true });
        writeFileSync(join(repo, name), text);
      }
      git("add", "--all");
      git("commit", "--quiet", "-m", what);
    };
    mkdirSync(repo);
    git("init", "--quiet");
    says("base");
    says("ours");

    const built = join(dir, "built");
    const sides = join(dir, "sides");
    run("bash", SIDES, "build", "HEAD^", sides, built);
    // What the job that builds them hands over is all that the others have.
    rmSync(join(repo, "target"), { recursive: true });
    run("chmod", "-R", "a-x,a+X", built);
    run("bash", SIDES, "lay", "HEAD^", sides, built);

    for (const side of ["ours", "base"]) {
      assert.equal(run(join(sides, side, "target/release/spul")), `${side}\n`);
      assert.match(git("-C", join(sides, side), "log", "-1", "--format=%s"), new RegExp(`^${side}$`, "m"));
    }
    assert.equal(run(join(built, "spul-bench")), "bench\n");
    assert.equal(run(join(built, "spul")), "ours\n");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
