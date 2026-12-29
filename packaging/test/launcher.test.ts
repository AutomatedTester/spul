import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after, test } from "node:test";
import { packageOf, programOf, systems } from "../src/systems.ts";

const dirs: string[] = [];
after(() => dirs.forEach((dir) => rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 })));

const here = systems.find((s) => s.os === process.platform && s.cpu.includes(process.arch as "x64" | "arm64"))!;

/** The launcher, installed beside a program that is Node.js itself, so that
 * its arguments say what the program does. */
function installed({ program = true } = {}): string {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "spul-launcher-")));
  dirs.push(dir);
  const spul = join(dir, "node_modules/@spul/test");
  mkdirSync(join(spul, "bin"), { recursive: true });
  writeFileSync(join(spul, "package.json"), '{"name":"@spul/test","type":"module"}');
  copyFileSync(resolve(import.meta.dirname, "../launcher/spul.js"), join(spul, "bin/spul.js"));
  if (program) {
    const system = join(dir, "node_modules", packageOf(here));
    mkdirSync(join(system, "bin"), { recursive: true });
    writeFileSync(join(system, "package.json"), "{}");
    copyFileSync(process.execPath, join(system, "bin", programOf(here)));
  }
  return join(spul, "bin/spul.js");
}

test("the program gets the arguments and standard input, and its exit code is the launcher's", () => {
  const code = "process.stdin.on('data', (d) => { console.log(process.argv[1] + d); process.exitCode = 7 })";
  const ran = spawnSync(process.execPath, [installed(), "-e", code, "two words"], { input: "!", encoding: "utf8" });
  assert.deepEqual([ran.stdout.trim(), ran.stderr, ran.status], ["two words!", "", 7]);
});

test("a signal reaches the program, which says how it ends", { skip: process.platform === "win32" }, async () => {
  const code = "process.on('SIGTERM', () => process.exit(143)); setInterval(() => {}, 1000); console.log('up')";
  const child = spawn(process.execPath, [installed(), "-e", code], { stdio: ["ignore", "pipe", "inherit"] });
  child.stdout.once("data", () => child.kill("SIGTERM"));
  const status = await new Promise((ended) => child.on("exit", ended));
  assert.equal(status, 143);
});

test("a program that cannot run is said to be one, with no crash", { skip: process.platform === "win32" }, () => {
  const launcher = installed();
  chmodSync(join(launcher, "../../../..", packageOf(here), "bin", programOf(here)), 0o644);
  const ran = spawnSync(process.execPath, [launcher, "test"], { encoding: "utf8" });
  assert.equal(ran.status, 3);
  assert.match(ran.stderr, /^spul: .* is not a program that you may run/);
});

test("a signal reaches it where Node.js cannot be replaced", { skip: process.platform === "win32" }, async () => {
  const code = "process.on('SIGTERM', () => process.exit(143)); setInterval(() => {}, 1000); console.log('up')";
  const old = "data:text/javascript,delete process.execve";
  const child = spawn(process.execPath, ["--import", old, installed(), "-e", code], { stdio: ["ignore", "pipe", "inherit"] });
  child.stdout.once("data", () => child.kill("SIGTERM"));
  const status = await new Promise((ended) => child.on("exit", ended));
  assert.equal(status, 143);
});

test("without the system's package it says what to do, and that it could not tell", () => {
  const ran = spawnSync(process.execPath, [installed({ program: false }), "test"], { encoding: "utf8" });
  assert.equal(ran.status, 3);
  assert.match(ran.stderr, new RegExp(`${packageOf(here)}.*is not installed`));
});
