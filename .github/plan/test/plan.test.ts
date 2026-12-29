import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { keeps, linux, windows } from "../src/parts.ts";
import { CHECKS, plan, reach, ruled, type Reach } from "../src/plan.ts";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const SHOPS = ["rails", "react", "vue"];
const names = (reached: Reach[]) => {
  const picked = plan(reached, SHOPS);
  return { linux: picked.linux.map((p) => `${p.part}, ${p.browser}`), windows: picked.windows.map((p) => p.part), shops: picked.shops };
};

test("a filter keeps what spul's own does", () => {
  assert.ok(keeps("cargo:spul-act,cargo:spul-browser", "cargo:spul-browser"));
  assert.ok(!keeps("cargo:,!cargo:spul-engine", "cargo:spul-engine"));
  assert.ok(keeps("!cargo:,!shop-", "npm:@spul/client"));
  assert.ok(!keeps("!cargo:,!shop-", "component:shop-vue-order-summary"));
});

test("each target that is no shop's is tested by one part on each system and browser", () => {
  const targets = ["cargo:spul", "cargo:spul-act", "cargo:spul-bench", "cargo:spul-browser", "cargo:spul-build", "cargo:spul-new", "npm:@spul/checkout", "npm:@spul/skill-scenarios", "npm:@spul/new", "py:spul-probe", CHECKS];
  // Shards and parts of one crate share a filter, so filters are what counts.
  const places = [linux.filter((p) => p.browser === "chrome"), linux.filter((p) => p.browser === "firefox"), windows];
  for (const parts of places) {
    const filters = [...new Set(parts.map((p) => p.filter))];
    for (const target of targets) assert.equal(filters.filter((f) => keeps(f, target)).length, 1, target);
  }
});

test("a change to Spul itself, or to how CI runs, runs everything", () => {
  const files = [
    "crates/spul-engine/src/lib.rs", "crates/spul-build/tests/samples/angular/package.json", "crates/spul-act/tests/common/mod.rs", "skills/agents-block.md",
    "spec/protocol.schema.json", "probe/web/src/idle.ts", "spul.toml", "Cargo.lock", "package-lock.json", ".gitattributes",
    ".github/workflows/ci.yml", ".github/workflows/shops.yml", ".github/actions/setup/action.yml", ".github/plan/src/plan.ts",
  ];
  for (const file of files) assert.equal(ruled(file), "everything", file);
  const all = plan([["npm:@spul/client"], "everything"], SHOPS);
  assert.deepEqual(all, { everything: true, linux, windows, shops: SHOPS });
});

test("a crate's own test file runs that crate's tests and the checks", () => {
  assert.deepEqual(names([reach("crates/spul-service/tests/services.rs", [], SHOPS)]), {
    linux: ["spul ci, chrome", "spul ci, firefox", "Rust rest, chrome", "Rust rest, firefox"],
    windows: ["spul ci", "Rust rest"],
    shops: [],
  });
});

test("a probe's own test file runs that probe's tests, not each service with the probe in it", () => {
  for (const file of ["probe/python/test/test_install.py", "probe/node/test/clock.test.ts"]) {
    assert.deepEqual(names([reach(file, ["npm:@spul/shop-vue", "npm:@spul/checkout"], SHOPS)]), { linux: ["spul ci, chrome", "spul ci, firefox"], windows: ["spul ci"], shops: [] }, file);
  }
});

test("a change to one shop runs that shop", () => {
  const { shops, linux } = names([reach("examples/shop-rails/app/models/order.rb", ["npm:@spul/shop-rails", "rb:shop-rails"], SHOPS)]);
  assert.deepEqual(shops, ["rails"]);
  assert.deepEqual(linux, ["spul ci, chrome", "spul ci, firefox"]);
});

test("a file that nothing is known of runs everything", () => {
  assert.equal(reach("examples/shop-rails/config/new.key", [], SHOPS), "everything");
  assert.equal(reach("new/thing.ts", [], SHOPS), "everything");
});

test("prose that no test reads runs nothing", () => {
  assert.deepEqual(names([reach("README.md", [], SHOPS), reach("LICENSE", [], SHOPS)]), { linux: [], windows: [], shops: [] });
});

test("a guide runs the tests that look guides up", () => {
  assert.deepEqual(names([reach("docs/adopting.md", [], SHOPS)]).linux, ["spul ci, chrome", "spul ci, firefox", "Rust rest, chrome", "Rust rest, firefox"]);
});

test("the table of supported frameworks runs every shop, since only their jobs can say that it is right", () => {
  assert.deepEqual(names([reach("docs/frameworks.md", [], SHOPS)]).shops, SHOPS);
  assert.deepEqual(names([reach("docs/frameworks/rails.md", [], SHOPS)]).shops, []);
});

test("the files Spul writes for agents run the check that they are up to date", () => {
  for (const file of ["AGENTS.md", "CLAUDE.md", ".claude/agents/spul-gap-closer.md", ".agents/skills/spul-run-tests/SKILL.md"]) {
    assert.deepEqual(names([reach(file, [], SHOPS)]), { linux: ["spul ci, chrome", "spul ci, firefox"], windows: ["spul ci"], shops: [] }, file);
  }
});

test("the scripts that each shop's job runs, run every shop", () => {
  assert.deepEqual(names([reach("examples/shop/scripts/gaps.ts", ["npm:@spul/shop"], SHOPS)]).shops, SHOPS);
});

test("a workflow that runs only by night or by hand runs nothing, and pull requests run no other", () => {
  assert.deepEqual(ruled(".github/workflows/speed-nightly.yml"), []);
  const called = [...readFileSync(join(root, ".github/workflows/ci.yml"), "utf8").matchAll(/uses: \.\/(\.github\/workflows\/\S+)/g)].map((m) => m[1]!);
  assert.ok(called.length >= 3);
  for (const file of called) assert.equal(ruled(file), "everything", file);
});

/** A repository with a stand-in for spul, and the outputs of main.ts for its last commit. */
function outputs(change: Record<string, string>, spul: string): Record<string, string> {
  const dir = mkdtempSync(join(tmpdir(), "spul-plan-test-"));
  try {
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", ...args], { cwd: dir, stdio: "pipe" });
    const write = (files: Record<string, string>) => {
      for (const [name, text] of Object.entries(files)) {
        mkdirSync(dirname(join(dir, name)), { recursive: true });
        writeFileSync(join(dir, name), text);
      }
      git("add", "--all");
      git("commit", "-m", "change");
    };
    git("init", "-q");
    write({ "examples/shop-rails/a.rb": "1", "examples/shop-vue/a.ts": "1" });
    write(change);
    const bin = join(dir, ".git", "spul");
    writeFileSync(bin, spul, { mode: 0o755 });
    const main = fileURLToPath(new URL("../src/main.ts", import.meta.url));
    const { GITHUB_STEP_SUMMARY: _, ...env } = process.env;
    const out = execFileSync(process.execPath, [main, "--root", dir, "--base", "HEAD^"], { env: { ...env, SPUL_BIN: bin }, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    return Object.fromEntries(out.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// The stand-in is a script, which Windows does not run by its first line.
const skip = process.platform === "win32" ? "the stand-in for spul is a script" : false;
const NODE = `#!${process.execPath}\n`;

test("the graph is asked about each changed file alone", { skip }, () => {
  // It answers with a shop for each file that differs from the commit it is given.
  const spul = `${NODE}const base = process.argv[process.argv.indexOf("--base") + 1];
const { execFileSync } = require("node:child_process");
const files = execFileSync("git", ["diff", "--name-only", base], { encoding: "utf8" }).trim().split("\\n");
if (files.length !== 1) throw new Error("not one file: " + files);
console.log(JSON.stringify({ run: [{ target: "npm:@spul/" + files[0].split("/")[1] }], handles: [] }));\n`;
  const one = outputs({ "examples/shop-vue/a.ts": "2" }, spul);
  assert.equal(one.everything, "false");
  assert.equal(one.shops, '["vue"]');
  const two = outputs({ "examples/shop-vue/a.ts": "2", "examples/shop-rails/new.rb": "1" }, spul);
  assert.equal(two.shops, '["rails","vue"]');
});

test("everything runs when the graph cannot be asked", { skip }, () => {
  for (const spul of [`${NODE}process.exit(3);\n`, `${NODE}console.log("{}");\n`]) {
    const out = outputs({ "examples/shop-vue/a.ts": "2" }, spul);
    assert.equal(out.everything, "true");
    assert.equal(out.shops, '["rails","vue"]');
    assert.equal(JSON.parse(out.linux!).length, linux.length);
  }
});
