// The suite's own Postgres servers: a stopped one leaves nothing behind.

import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { remove } from "../src/postgres.ts";

test("a server's directory is deleted once the last of its processes has ended", async () => {
  const dir = mkdtempSync(join(tmpdir(), "conformance-pg-"));
  const data = join(dir, "data");
  mkdirSync(data);
  // A server's processes run in its data directory, which Windows does not
  // delete while one of them does.
  const program = "process.stdout.write('up'); setTimeout(() => {}, 500)";
  const last = spawn(process.execPath, ["-e", program], { cwd: data, stdio: ["ignore", "pipe", "inherit"] });
  const ended = once(last, "exit");
  await once(last.stdout, "data");
  remove(dir);
  assert.equal(existsSync(dir), false);
  await ended;
});
