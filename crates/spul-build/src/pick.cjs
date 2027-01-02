"use strict";
// Has node's own test runner run only the tests a run picked. Every node
// process a test script starts loads this first, as the script can start the
// runner itself or through another tool.
const { globSync, realpathSync, writeFileSync } = require("node:fs");
const { join, relative, resolve, sep } = require("node:path");
const { isMainThread } = require("node:worker_threads");
const DIR = __DIR__;
const { files, options } = __PICK__;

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

const runs = process.execArgv.includes("--test");
if (process.env.NODE_TEST_CONTEXT || process.env.SPUL_IN_A_RUNNER) {
  // What a test starts is its own, and runs all its tests.
  process.env.NODE_OPTIONS = (process.env.NODE_OPTIONS ?? "").replace(options, "");
} else if (isMainThread && within.length > 0 && runs && globSync) {
  const own = process.argv.slice(1);
  const patterns = own.length > 0 ? own : [`**/${TEST}`, "**/test/**/*.{js,mjs,cjs,ts,mts,cts}"];
  const found = globSync(patterns, { exclude: (f) => /(^|[\\/])node_modules([\\/]|$)/.test(typeof f === "string" ? f : f.name) });
  const kept = [...new Set(found.map(real))].filter(picked).sort();
  if (kept.length === 0) {
    writeFileSync(join(DIR, `${process.pid}.none`), "none");
    process.exit(0);
  }
  process.argv.splice(1, own.length, ...kept.map((f) => literal(relative(process.cwd(), f).replaceAll("\\", "/"))));
} else if (isMainThread && within.length > 0 && /[._-]test\.[cm]?[jt]s$/.test(process.argv[1] ?? "") && !picked(real(process.argv[1]))) {
  // A test file that the script runs without the runner.
  writeFileSync(join(DIR, `${process.pid}.none`), "none");
  process.exit(0);
}
