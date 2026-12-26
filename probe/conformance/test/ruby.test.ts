// The Ruby probe's own tests, which are Ruby (probe/ruby/test).

import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { missingRuby, ruby, rubyProbe } from "../src/ruby.ts";

test("the Ruby probe passes its own tests", { skip: missingRuby(), timeout: process.platform === "win32" ? 400_000 : 120_000 }, async () => {
  // Not this run's: the tests say which they set.
  const { RUBYOPT: _, RUBYLIB: __, ...env } = process.env;
  const child = spawn(ruby, ["-S", "bundle", "exec", "rake", "test"], { cwd: rubyProbe, env });
  let output = "";
  child.stdout.on("data", (chunk) => (output += String(chunk)));
  child.stderr.on("data", (chunk) => (output += String(chunk)));
  const code = await new Promise((resolve, reject) => child.on("error", reject).on("close", resolve));
  assert.equal(code, 0, output);
});
