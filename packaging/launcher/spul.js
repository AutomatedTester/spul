#!/usr/bin/env node
// Runs the `spul` program in the package for this system, which npm installs
// beside this one as an optional dependency.
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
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

function program() {
  const system = `${process.platform}-${process.arch}`;
  const name = PACKAGES[system];
  if (name === undefined) {
    return { why: `Spul has no program for ${system}. It has one for ${Object.keys(PACKAGES).join(", ")}.` };
  }
  try {
    const manifest = createRequire(import.meta.url).resolve(`${name}/package.json`);
    const path = join(dirname(manifest), "bin", process.platform === "win32" ? "spul.exe" : "spul");
    if (existsSync(path)) return { path };
  } catch {
    // Not installed.
  }
  const libc = process.platform === "linux" ? " On Linux it needs glibc, which Alpine does not have." : "";
  return {
    why:
      `the package ${name}, which has Spul's program for this system, is not installed. Install spul again here, ` +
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
  // Windows, which has no such call, tells every program on a console of a
  // Ctrl-C. This one waits for Spul to stop, and ends as it did. Windows ends
  // Spul when this process is ended.
  for (const signal of ["SIGINT", "SIGBREAK", "SIGHUP"]) process.on(signal, () => {});
  const child = spawn(path, args, { stdio: "inherit" });
  child.on("error", (error) => {
    console.error(`spul: cannot run ${path}: ${error.message}`);
    process.exitCode = TOOL_ERROR;
  });
  child.on("exit", (code) => {
    process.exitCode = code ?? TOOL_ERROR;
  });
}
