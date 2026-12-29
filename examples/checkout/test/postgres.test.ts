// The throwaway Postgres the other tests run on.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, rmSync } from "node:fs";
import { rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { test } from "node:test";
import pg from "pg";
import { findPostgres, freePort, startPostgres } from "../scripts/postgres.ts";

const found = findPostgres();
const skip = "missing" in found && process.env["SPUL_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;

/** Starts a server, and connects to it to ask where its files are. */
async function start() {
  if ("missing" in found) throw new Error(found.missing);
  const server = await startPostgres(found.bin);
  const client = new pg.Client({ connectionString: server.url("postgres") });
  // Ending the server breaks its connections.
  client.on("error", () => {});
  const ended = new Promise<void>((done) => client.once("end", done));
  await client.connect();
  const { rows } = await client.query<{ data_directory: string }>("SHOW data_directory");
  return { server, ended, data: rows[0]!.data_directory };
}

test("a server's port is none that the system gives to a connection", async () => {
  for (let i = 0; i < 20; i++) {
    const port = await freePort();
    assert.ok(port < 32_768, `${port} may be taken while the server's files are made`);
  }
});

test("a server that pg_ctl cannot stop is ended all the same, and deleted", { skip, timeout: 60_000 }, async () => {
  const { server, ended, data } = await start();
  // Without it, pg_ctl takes the server for one that does not run.
  rmSync(join(data, "postmaster.pid"));
  server.stop();
  await ended;
  assert.equal(existsSync(dirname(data)), false, "its directory is still there");
});

/** Runs a program that works in `data`, which Windows does not delete until
 * the program has ended. It says when it is there, and then runs `script`. */
async function hold(data: string, script: string) {
  const other = spawn(process.execPath, ["-e", `console.log("here"); ${script}`], { cwd: data });
  const exited = once(other, "exit");
  await once(other.stdout, "data");
  return { other, exited };
}

test("a directory that a program soon leaves is deleted", { skip, timeout: 60_000 }, async () => {
  const { server, ended, data } = await start();
  const { exited } = await hold(data, "setTimeout(() => process.exit(), 2000)");
  server.stop();
  await ended;
  assert.equal(existsSync(dirname(data)), false, "its directory is still there");
  await exited;
});

test("a program that stays in a server's directory does not fail the tests that used it", { skip, timeout: 60_000 }, async () => {
  const { server, ended, data } = await start();
  const { other, exited } = await hold(data, "process.stdin.resume()");
  try {
    server.stop();
    await ended;
    assert.equal(existsSync(data), process.platform === "win32");
  } finally {
    other.stdin.end();
    await exited;
    await rm(dirname(data), { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});
