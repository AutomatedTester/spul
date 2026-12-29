#!/usr/bin/env node
// Runs the `spul` program in the package for this system, which npm installs
// beside this one as an optional dependency.
import { spawn } from "node:child_process";
import { accessSync, constants, existsSync } from "node:fs";
import { createRequire } from "node:module";
import { constants as os } from "node:os";
import { dirname, join } from "node:path";

/** The package for each system. Windows on arm64 runs x64 programs. */
const PACKAGES = {
  "darwin-arm64": "@spul/darwin-arm64",
  "darwin-x64": "@spul/darwin-x64",
  "linux-arm64": "@spul/linux-arm64",
  "linux-x64": "@spul/linux-x64",
  "win32-arm64": "@spul/win32-x64",
  "win32-x64": "@spul/win32-x64",
};

/** Spul could not tell: neither a pass nor a fail (see `spul --help`). */
const TOOL_ERROR = 3;

const GLIBC = "On Linux it needs glibc, which Alpine does not have.";

/** The program, unless this system cannot run it. Node.js ends with a crash
 * report when it is replaced by one that cannot. */
function runnable(path) {
  // Without this a report may look up the names of hosts.
  process.report.excludeNetwork = true;
  if (process.platform === "linux" && !process.report.getReport().header.glibcVersionRuntime) {
    return { why: `this system cannot run Spul's program. ${GLIBC}` };
  }
  try {
    accessSync(path, constants.X_OK);
    return { path };
  } catch {
    return { why: `${path} is not a program that you may run. Install @spul/test again.` };
  }
}

function program() {
  const system = `${process.platform}-${process.arch}`;
  const name = PACKAGES[system];
  if (name === undefined) {
    return { why: `Spul has no program for ${system}. It has one for ${Object.keys(PACKAGES).join(", ")}.` };
  }
  try {
    const manifest = createRequire(import.meta.url).resolve(`${name}/package.json`);
    const path = join(dirname(manifest), "bin", process.platform === "win32" ? "spul.exe" : "spul");
    if (existsSync(path)) return runnable(path);
  } catch {
    // Not installed.
  }
  const libc = process.platform === "linux" ? ` ${GLIBC}` : "";
  return {
    why:
      `the package ${name}, which has Spul's program for this system, is not installed. Install @spul/test again here, ` +
      `with optional dependencies and not from a node_modules made on another system.${libc}`,
  };
}

const { path, why } = program();
const args = process.argv.slice(2);
if (path === undefined) {
  console.error(`spul: ${why}`);
  process.exitCode = TOOL_ERROR;
} else if (process.platform !== "win32" && typeof process.execve === "function") {
  // Spul takes this process's place, so that signals, a closed terminal and
  // whoever waits for it all meet Spul itself.
  process.execve(path, [path, ...args], process.env);
} else {
  // Windows has no such call, and nor do some versions of Node.js 23. A
  // Ctrl-C reaches every program of a terminal, so this one only waits for
  // Spul to stop, and ends as it did. Windows ends Spul when this process is
  // ended; elsewhere Spul has to be told.
  const child = spawn(path, args, { stdio: "inherit" });
  for (const signal of ["SIGINT", "SIGBREAK", "SIGHUP"]) process.on(signal, () => {});
  process.on("SIGTERM", () => child.kill("SIGTERM"));
  child.on("error", (error) => {
    console.error(`spul: cannot run ${path}: ${error.message}`);
    process.exitCode = TOOL_ERROR;
  });
  child.on("exit", (code, signal) => {
    process.exitCode = code ?? 128 + os.signals[signal];
  });
}
