import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { keeps, linux, windows } from "../src/parts.ts";
import { CHECKS, plan, reach, ruled, type Reach } from "../src/plan.ts";
import { needed, type Need } from "../src/windows.ts";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const SHOPS = ["rails", "react", "vue"];
const names = (reached: Reach[], need: Need = "all") => {
  const picked = plan(reached.map((reach) => ({ reach, windows: need })), SHOPS);
  return { linux: picked.linux.map((p) => `${p.part}, ${p.browser}`), windows: picked.windows.map((p) => p.part), shops: picked.shops };
};

test("a filter keeps what spul's own does", () => {
  assert.ok(keeps("cargo:spul-act,cargo:spul-browser", "cargo:spul-browser"));
  assert.ok(!keeps("cargo:,!cargo:spul-engine", "cargo:spul-engine"));
  assert.ok(keeps("!cargo:,!shop-", "npm:@spul/client"));
  assert.ok(!keeps("!cargo:,!shop-", "component:shop-vue-order-summary"));
});

test("each target that is no shop's is tested by one part on each system and browser", () => {
  const targets = ["cargo:spul", "cargo:spul-act", "cargo:spul-bench", "cargo:spul-browser", "cargo:spul-build", "cargo:spul-new", "npm:@spul/checkout", "npm:@spul/skill-scenarios", "npm:@spul/new", CHECKS];
  // Shards and parts of one crate share a filter, so filters are what counts.
  const places = [linux.filter((p) => p.browser === "chrome"), linux.filter((p) => p.browser === "firefox"), windows];
  for (const parts of places) {
    const filters = [...new Set(parts.map((p) => p.filter))];
    for (const target of targets) assert.equal(filters.filter((f) => keeps(f, target)).length, 1, target);
  }
});

test("spul-engine's test files are shared by two jobs on Windows and in Firefox, none left out", () => {
  const workflow = (name: string) => readFileSync(join(root, ".github/workflows", name), "utf8");
  for (const [parts, file] of [[windows, "windows.yml"], [linux.filter((p) => p.browser === "firefox"), "ci.yml"]] as const) {
    const [first, second, ...more] = parts.filter((p) => keeps(p.filter, "cargo:spul-engine"));
    assert.ok(first?.tests, file);
    assert.equal(second?.tests, `not (${first.tests})`);
    assert.deepEqual(more, []);
    // A job that did not keep to its files would run them all.
    assert.match(workflow(file), /TESTS: \$\{\{ matrix\.tests \}\}/);
  }
});

test("the service probes' own tests, which use no browser, run once on each system", () => {
  for (const target of ["py:spul-probe", "rb:ruby", "npm:@spul/probe-node", "npm:@spul/probe-conformance"]) {
    assert.deepEqual(linux.filter((p) => keeps(p.filter, target)).map((p) => `${p.part}, ${p.browser}`), ["spul ci, chrome"], target);
    assert.deepEqual(windows.filter((p) => keeps(p.filter, target)).map((p) => p.part), ["probes"], target);
  }
  // The web probe's do.
  assert.equal(linux.filter((p) => keeps(p.filter, "npm:@spul/probe-web")).length, 2);
});

test("a change to Spul itself, or to how CI runs, runs everything", () => {
  const files = [
    "crates/spul-engine/src/lib.rs", "crates/spul-build/tests/samples/angular/package.json", "crates/spul-act/tests/common/mod.rs",
    "spec/protocol.schema.json", "probe/web/src/idle.ts", "spul.toml", "Cargo.lock", "package-lock.json", ".gitattributes",
    ".github/workflows/ci.yml", ".github/workflows/shops.yml", ".github/actions/setup/action.yml", ".github/plan/src/plan.ts",
  ];
  for (const file of files) assert.equal(ruled(file), "everything", file);
  const all = plan([{ reach: ["npm:@spul/client"], windows: "small" }, { reach: "everything", windows: "all" }], SHOPS);
  assert.deepEqual(all, { everything: true, linux, windows, shops: SHOPS, windowsShops: SHOPS });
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
    assert.deepEqual(names([reach(file, ["npm:@spul/shop-vue", "npm:@spul/checkout"], SHOPS)]), { linux: ["spul ci, chrome", "spul ci, firefox"], windows: ["spul ci", "probes"], shops: [] }, file);
  }
});

test("a change to the website runs none of these, as it has a job of its own", () => {
  for (const file of ["site/src/pages/new.astro", "site/README.md", "site/public/icon.svg", "site/suite/site.e2e.ts"]) {
    assert.deepEqual(names([reach(file, ["npm:spul-site"], SHOPS)]), { linux: [], windows: [], shops: [] }, file);
    assert.deepEqual(reach(file, [], SHOPS), [], file);
  }
  // But for its packages, which are part of the build graph that a test reads.
  assert.ok(names([reach("site/package.json", ["npm:spul-site"], SHOPS)]).linux.includes("Rust build, gaps and bench, chrome"));
  for (const target of ["npm:spul-site", "npm:@spul/site-suite"]) {
    for (const parts of [linux, windows]) assert.ok(!parts.some(({ filter }) => keeps(filter, target)), target);
  }
});

test("a change to one shop runs that shop", () => {
  const { shops, linux } = names([reach("examples/shop-rails/app/models/order.rb", ["npm:@spul/shop-rails", "rb:shop-rails"], SHOPS)]);
  assert.deepEqual(shops, ["rails"]);
  assert.deepEqual(linux, ["spul ci, chrome", "spul ci, firefox"]);
});

test("shared code of Spul runs a small check on Windows, and code for Unix none", () => {
  const all = linux.map((p) => `${p.part}, ${p.browser}`);
  const small = plan([{ reach: "everything", windows: "small" }], SHOPS);
  assert.deepEqual(small.windows.map((p) => p.part), ["Rust build, gaps and bench", "Rust rest"]);
  assert.deepEqual(small.windowsShops, []);
  // It left some out, which the table of frameworks has to know.
  assert.equal(small.everything, false);
  assert.deepEqual(names(["everything"], "none"), { linux: all, windows: [], shops: SHOPS });
});

test("the small check is of what the change can affect", () => {
  // A crate's own test file.
  assert.deepEqual(names([["cargo:spul-engine", CHECKS]], "small").windows, ["Rust engine 1", "Rust engine 2"]);
  // A probe, whose own tests are in this part, though crates' tests load it too.
  assert.deepEqual(names([["py:spul-probe", "cargo:spul", "cargo:spul-bench", CHECKS]], "small").windows, ["spul ci", "probes"]);
  // "spul ci" has the suites that run services with the probe, and other packages.
  assert.deepEqual(names([["npm:@spul/client", CHECKS]], "small").windows, ["spul ci"]);
  assert.deepEqual(names([[]], "small").windows, []);
});

test("a file for Windows runs there what it can affect itself, not what the other files can", () => {
  const picked = plan([
    { reach: "everything", windows: "small" },
    { reach: ["cargo:spul-engine", CHECKS], windows: "all" },
    { reach: ["npm:@spul/shop-rails"], windows: "all" },
  ], SHOPS);
  assert.deepEqual(picked.windows.map((p) => p.part), ["spul ci", "Rust engine 1", "Rust engine 2", "Rust build, gaps and bench", "Rust rest"]);
  assert.deepEqual(picked.shops, SHOPS);
  assert.deepEqual(picked.windowsShops, ["rails"]);
});

test("a file's name or its code says what it needs on Windows", () => {
  const all: [string, string[]][] = [
    ["crates/spul-browser/src/browser/system_windows.rs", [""]],
    ["crates/a/src/a.rs", ["", "#[cfg(windows)]\nfn a() {}"]],
    // Code for one platform that the change takes away counts too.
    ["crates/a/src/a.rs", ["if cfg!(not(windows)) {}", ""]],
    ["crates/a/src/a.rs", ["#[cfg(any(\n    target_os = \"linux\",\n    test\n))]"]],
    ["crates/a/src/a.rs", ["use std::os::unix::fs::symlink;"]],
    ["crates/a/Cargo.toml", ["[target.'cfg(windows)'.dependencies]"]],
    ["e2e/src/daemon.ts", ['process.platform === "win32"']],
    ["probe/python/src/a.py", ['if os.name == "nt":']],
    ["probe/ruby/lib/a.rb", ["Gem.win_platform?"]],
    // Which versions are installed can differ by platform.
    ["examples/shop-rails/Gemfile.lock", [""]],
    ["package-lock.json", [""]],
    // How each service starts, which Windows does in its own way.
    ["spul.toml", [""]],
    // What it claims of Windows.
    ["docs/frameworks.md", [""]],
    ["examples/shop/scripts/gaps.ts", ['symlinkSync(a, b, "junction")']],
    ["examples/shop-rails/test/test_helper.rb", ["Process.respond_to?(:fork)"]],
    ["crates/a/src/a.rs", ["#[cfg(test)]\nmod tests {\n    #[cfg(windows)]\n    fn a() {}\n}\n"]],
    ["crates/a/src/a.rs", ["#[cfg(test)]\nmod tests {\n}\n\n#[cfg(unix)]\nfn a() {}\n"]],
    ["crates/a/tests/a.rs", ["if cfg!(windows) {}"]],
    [".github/workflows/windows.yml", [""]],
    [".gitattributes", [""]],
  ];
  for (const [file, texts] of all) assert.equal(needed(file, ["x"], texts), "all", `${file}: ${texts}`);
  const small: [string, string[]][] = [
    ["crates/a/src/a.rs", ["// On Windows this differs.\nfn a() {}"]],
    // How shared code picks the file for a platform.
    ["crates/a/src/a.rs", ['#[cfg_attr(windows, path = "a_windows.rs")]\n#[cfg_attr(not(windows), path = "a_unix.rs")]\nmod a;']],
    // Windows never builds these tests.
    ["crates/a/src/a.rs", ["fn a() {}\n\n#[cfg(test)]\nmod tests {\n    use std::os::unix::fs::symlink;\n    #[cfg(unix)]\n    fn a() {}\n    #[cfg(not(windows))]\n    fn b() {}\n}\n"]],
    ["crates/a/src/a.rs", ["#[cfg(all(test, unix))]\nmod a_check;"]],
    ["crates/a/tests/a.rs", ["#[cfg(target_os = \"linux\")]\nfn a() {}"]],
    ["liveview/src/view.ts", ["const windows = 1;"]],
  ];
  for (const [file, texts] of small) assert.equal(needed(file, ["x"], texts), "small", `${file}: ${texts}`);
  for (const file of ["crates/a/src/a_unix.rs", "crates/a/src/a_linux.rs", "crates/a/src/a_macos.rs"]) {
    assert.equal(needed(file, "everything", ["#[cfg(target_os = \"linux\")]"]), "none", file);
  }
});

test("a file with nothing to run needs nothing on Windows, and one nothing is known of needs all", () => {
  assert.equal(needed("README.md", [], ["os.name"]), "none");
  assert.equal(needed("docs/adopting.md", ["cargo:spul"], [""]), "none");
  assert.equal(needed("new/thing.xyz", "everything", [""]), "all");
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

test("a skill runs its scenarios, the command line's tests and the check that the files for agents are up to date", () => {
  for (const file of ["skills/agents-block.md", "skills/spul-run-tests/SKILL.md", "skills/subagents/spul-gap-closer.toml"]) {
    const reached = reach(file, [], SHOPS);
    assert.deepEqual(names([reached], needed(file, reached, [""])), {
      linux: [
        "spul ci, chrome", "spul ci, firefox", "skills 1, chrome", "skills 2, chrome", "skills 1, firefox", "skills 2, firefox",
        "Rust rest, chrome", "Rust rest, firefox",
      ],
      windows: ["spul ci", "Rust rest"],
      shops: [],
    }, file);
  }
});

test("each target that says it reads the skills is run by a change to one", () => {
  const read = (file: string) => readFileSync(join(root, file), "utf8");
  const declared = [...read("spul.toml").matchAll(/^\[build\.targets\."([^"]+)"\]\n(?:(?!\[).*\n)*?inputs = \[[^\]]*"skills["/]/gm)].map((m) => m[1]!);
  // The crates that take the skills compiled into spul-skills.
  const crates = readdirSync(join(root, "crates")).filter((crate) => /^spul-skills\b/m.test(read(`crates/${crate}/Cargo.toml`)));
  assert.ok(declared.length >= 2 && crates.length >= 2);
  const reached = reach("skills/agents-block.md", [], SHOPS);
  for (const target of [...declared, ...crates.map((crate) => `cargo:${crate}`)]) assert.ok(reached.includes(target), target);
});

test("the scripts that each shop's job runs, run every shop", () => {
  assert.deepEqual(names([reach("examples/shop/scripts/gaps.ts", ["npm:@spul/shop"], SHOPS)]).shops, SHOPS);
});

test("a workflow that runs only by night or by hand runs nothing, and pull requests run no other", () => {
  for (const name of ["speed-nightly", "skills-replays", "release", "site-publish"]) assert.deepEqual(ruled(`.github/workflows/${name}.yml`), []);
  const called = [...readFileSync(join(root, ".github/workflows/ci.yml"), "utf8").matchAll(/uses: \.\/(\.github\/workflows\/\S+)/g)].map((m) => m[1]!);
  assert.ok(called.length >= 2);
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
  assert.equal(one["windows-shops"], "[]");
  const taken = outputs({ "examples/shop-vue/a.ts": 'if (process.platform === "win32") {}' }, spul);
  assert.equal(taken["windows-shops"], '["vue"]');
});

test("a run started by hand leaves out Windows, unless it is asked for", () => {
  const main = fileURLToPath(new URL("../src/main.ts", import.meta.url));
  const { GITHUB_STEP_SUMMARY: _, ...env } = process.env;
  const run = (...args: string[]) => {
    const out = execFileSync(process.execPath, [main, "--everything", ...args], { env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    return Object.fromEntries(out.trim().split("\n").map((line) => line.split(/=(.*)/s).slice(0, 2)));
  };
  const all = run();
  assert.notEqual(all.windows, "[]");
  assert.notEqual(all["windows-shops"], "[]");
  // What is left out, the table of supported frameworks must not be read from.
  assert.deepEqual(run("--no-windows"), { ...all, everything: "false", windows: "[]", "windows-shops": "[]" });

  const ci = readFileSync(join(root, ".github/workflows/ci.yml"), "utf8");
  const what = /WHAT: \$\{\{ (.*) \}\}/.exec(ci)![1]!;
  const when = (event_name: string, ref: string, windows?: boolean) =>
    new Function("github", "inputs", `return ${what}`)({ event_name, ref }, { windows }) as string;
  assert.equal(when("pull_request", "refs/pull/1/merge"), "--base=HEAD^1");
  assert.equal(when("push", "refs/heads/trunk"), "--everything");
  assert.equal(when("workflow_dispatch", "refs/heads/one", false), "--everything --no-windows");
  assert.equal(when("workflow_dispatch", "refs/heads/one", true), "--everything");
});

test("everything runs when the graph cannot be asked", { skip }, () => {
  for (const spul of [`${NODE}process.exit(3);\n`, `${NODE}console.log("{}");\n`]) {
    const out = outputs({ "examples/shop-vue/a.ts": "2" }, spul);
    assert.equal(out.everything, "true");
    assert.equal(out.shops, '["rails","vue"]');
    assert.equal(JSON.parse(out.linux!).length, linux.length);
    assert.equal(JSON.parse(out.windows!).length, windows.length);
  }
});
