"use strict";
// Has node's own test runner run only the tests a run picked, and as many
// files at once as it should. Every node process a test script starts loads
// this first, as the script can start the runner itself or through another
// tool.
const { spawnSync } = require("node:child_process");
const { globSync, realpathSync, writeFileSync } = require("node:fs");
const { join, relative, resolve, sep } = require("node:path");
const { isMainThread } = require("node:worker_threads");
const DIR = __DIR__;
const { files, part, options, workers, byDefault } = __PICK__;

const real = (path) => {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
};
const within = files.map(real);
const picked = (path) => within.some((f) => path === f || path.startsWith(f + sep));
const TEST = "{test,test-*,*[._-]test}.{js,mjs,cjs,ts,mts,cts}";
// A file's path as the pattern that only it has.
const literal = (path) => path.replace(/[[\]{}()*?]/g, "[$&]");

// Node's flags with the count they should have, or nothing when they have it
// already. Its runner reads the count before any module of ours can change it,
// and takes none from NODE_OPTIONS.
const counted = (flags) => {
  const FLAG = "--test-concurrency";
  const at = flags.findLastIndex((f) => f === FLAG || f.startsWith(`${FLAG}=`));
  const own = at < 0 ? undefined : flags[at] === FLAG ? flags[at + 1] : flags[at].slice(FLAG.length + 1);
  const count = String(workers ?? own ?? byDefault);
  // Files that share a process take turns, and a debugger has one port.
  if (own === count || flags.some((f) => /^--(experimental-)?test-isolation(=none)?$|^--inspect/.test(f))) return undefined;
  const others = flags.filter((f, i) => !(f === FLAG || f.startsWith(`${FLAG}=`) || flags[i - 1] === FLAG));
  return [...others, `${FLAG}=${count}`];
};

const runs = process.execArgv.includes("--test");
// Node.js 18 and some of 20 have no such flag.
const known = parseInt(process.versions.node) >= 22;
const first = known && isMainThread && runs && !process.env.NODE_TEST_CONTEXT && !process.env.SPUL_IN_A_RUNNER;
const flags = first ? counted(process.execArgv) : undefined;
if (flags) {
  const args = [...flags, ...process.argv.slice(1)];
  // In this process's place, so that a signal to it reaches the runner.
  if (process.execve && process.platform !== "win32") process.execve(process.execPath, [process.execPath, ...args], process.env);
  const { status, signal, error } = spawnSync(process.execPath, args, { stdio: "inherit" });
  if (error) throw error;
  if (signal) process.kill(process.pid, signal);
  process.exit(status ?? 1);
}
if (process.env.NODE_TEST_CONTEXT || process.env.SPUL_IN_A_RUNNER) {
  // What a test starts is its own, and runs all its tests.
  process.env.NODE_OPTIONS = (process.env.NODE_OPTIONS ?? "").replace(options, "");
} else if (isMainThread && (within.length > 0 || part) && runs && globSync) {
  const own = process.argv.slice(1);
  const patterns = own.length > 0 ? own : [`**/${TEST}`, "**/test/**/*.{js,mjs,cjs,ts,mts,cts}"];
  const found = globSync(patterns, { exclude: (f) => /(^|[\\/])node_modules([\\/]|$)/.test(typeof f === "string" ? f : f.name) });
  const all = [...new Set(found.map(real))].filter((f) => within.length === 0 || picked(f)).sort();
  const kept = part ? all.filter((_, i) => i % part.of === part.index) : all;
  if (kept.length === 0 && found.length > 0) {
    writeFileSync(join(DIR, `${process.pid}.none`), "none");
    process.exit(0);
  }
  // Where the script's own files are not there, the runner says so.
  if (found.length > 0) process.argv.splice(1, own.length, ...kept.map((f) => literal(relative(process.cwd(), f).replaceAll("\\", "/"))));
} else if (isMainThread && within.length > 0 && /[._-]test\.[cm]?[jt]s$/.test(process.argv[1] ?? "") && !picked(real(process.argv[1]))) {
  // A test file that the script runs without the runner.
  writeFileSync(join(DIR, `${process.pid}.none`), "none");
  process.exit(0);
}
