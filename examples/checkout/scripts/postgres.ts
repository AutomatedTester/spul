// A throwaway Postgres server for the checkout's tests and for running the
// app by hand: a fresh cluster in a temporary directory, on a free port,
// with each database built from its migrations.
//
// Postgres is found through SPUL_POSTGRES_BIN (its bin directory), then
// `pg_config --bindir`, then /usr/lib/postgresql/<version>/bin. It will not
// run as root, but on Windows an administrator can start it: pg_ctl gives up
// those rights for it.
import { spawnSync } from "node:child_process";
import { randomInt } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const windows = process.platform === "win32";

export const DB = join(import.meta.dirname, "../db");

/** The bin directory of a usable Postgres, or why there is none. */
export function findPostgres(): { bin: string } | { missing: string } {
  if (process.getuid?.() === 0) return { missing: "Postgres will not run as root" };
  const candidates: string[] = [];
  const given = process.env["SPUL_POSTGRES_BIN"];
  if (given) candidates.push(given);
  const config = spawnSync("pg_config", ["--bindir"], { encoding: "utf8" });
  if (config.status === 0) candidates.push(config.stdout.trim());
  const lib = "/usr/lib/postgresql";
  if (existsSync(lib)) {
    const versions = readdirSync(lib).filter((v) => /^\d+$/.test(v)).sort((a, b) => Number(b) - Number(a));
    candidates.push(...versions.map((v) => join(lib, v, "bin")));
  }
  const has = (dir: string, program: string) => existsSync(join(dir, windows ? `${program}.exe` : program));
  const bin = candidates.find((dir) => has(dir, "initdb") && has(dir, "pg_ctl"));
  return bin ? { bin } : { missing: "no Postgres found: set SPUL_POSTGRES_BIN to its bin directory" };
}

/**
 * A port nothing listens on right now. It is from below the range the system
 * gives to connections, or one could take it before the server starts.
 */
export async function freePort(): Promise<number> {
  for (;;) {
    const port = 10_000 + randomInt(20_000);
    if (await isFree(port)) return port;
  }
}

function isFree(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const server = createServer();
    server.once("error", () => resolve(false));
    server.listen(port, "127.0.0.1", () => server.close(() => resolve(true)));
  });
}

export interface Postgres {
  /** The URL of a database on this server. */
  url(database: string): string;
  /** Creates a database and applies db/<name>/migrations in name order. */
  createDatabase(name: string): void;
  stop(): void;
}

function run(program: string, args: string[], env: NodeJS.ProcessEnv = process.env): string {
  const result = spawnSync(program, args, { encoding: "utf8", env });
  if (result.error) throw new Error(`cannot run ${program}: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`${program} ${args.join(" ")} exited with ${result.status}: ${result.stderr}`);
  return result.stdout;
}

/** Starts the server of the cluster in `data` with `pg_ctl`, whose output is
 * not read: on Windows the server keeps it open for as long as it runs. */
function start(bin: string, data: string, log: string, options: string): void {
  const args = ["--pgdata", data, "--log", log, "--options", options, "--wait", "start"];
  const { error, status } = spawnSync(join(bin, "pg_ctl"), args, { stdio: "ignore" });
  if (error) throw new Error(`cannot run pg_ctl: ${error.message}`);
  if (status !== 0) throw new Error(`Postgres did not start; its log:\n${existsSync(log) ? readFileSync(log, "utf8") : "(none)"}`);
}

/** The process id of the server of the cluster in `data`, while it runs. */
function serverId(data: string): number | undefined {
  const lock = join(data, "postmaster.pid");
  return existsSync(lock) ? Number(readFileSync(lock, "utf8").split("\n")[0]) || undefined : undefined;
}

/** Whether process `pid` is a Postgres that still runs; the id can be another
 * process's by now. Where nothing can name it, any process with it counts. */
function runs(pid: number): boolean {
  const { error, stdout, stderr } = windows
    ? spawnSync("tasklist", ["/NH", "/FI", `PID eq ${pid}`, "/FI", "IMAGENAME eq postgres.exe"], { encoding: "utf8" })
    : spawnSync("ps", ["-o", "stat=", "-o", "comm=", "-p", String(pid)], { encoding: "utf8" });
  if (error || stderr !== "") {
    try {
      return process.kill(pid, 0);
    } catch {
      return false;
    }
  }
  // One in state Z has ended, and waits for its parent to notice.
  return /postgres/.test(stdout) && !stdout.trim().startsWith("Z");
}

/** Stops this thread for `ms`: a server is stopped from code that cannot await. */
function pause(ms: number): void {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

/** Stops the server `pid` of the cluster in `data`, and waits until it has
 * gone. `pg_ctl` can fail to stop it, as on a very slow machine, and then it
 * is ended without it. When `pg_ctl` does stop it, on Windows it can say so a
 * moment before the process ends. */
function end(bin: string, data: string, pid: number | undefined): void {
  const args = ["--pgdata", data, "--mode", "immediate", "--wait", "stop"];
  const { error, status, stderr } = spawnSync(join(bin, "pg_ctl"), args, { encoding: "utf8" });
  if (pid === undefined || (status === 0 && !windows)) return;
  const why = status === 0 ? "pg_ctl said it had stopped" : `pg_ctl did not stop it: ${error?.message ?? stderr.trim()}`;
  if (status !== 0 && runs(pid)) {
    console.warn(`ending the Postgres server ${pid}: ${why}`);
    if (windows) {
      spawnSync("taskkill", ["/T", "/F", "/PID", String(pid)]);
    } else {
      try {
        // What pg_ctl sends. Killed, it would leave its shared memory behind.
        process.kill(pid, "SIGQUIT");
      } catch {
        // It has just ended, or `runs` finds that it has not.
      }
    }
  }
  const deadline = Date.now() + 10_000;
  while (runs(pid)) {
    if (Date.now() > deadline) throw new Error(`the Postgres server ${pid} still runs; ${why}`);
    pause(50);
  }
}

/** Deletes a stopped server's directory. On Windows a program can hold it for
 * a while longer: the server's last processes, or one that is not ours, such
 * as a virus scanner. That says nothing about what was tested, so a directory
 * still held after a few seconds is left in the system's temporary directory. */
function remove(dir: string): void {
  const deadline = Date.now() + 5_000;
  for (;;) {
    try {
      // Its `maxRetries` does not cover a directory that is busy.
      rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
      return;
    } catch (error) {
      if (!windows) throw error;
      if (Date.now() > deadline) {
        console.warn(`left ${dir} behind, as a program holds it: ${(error as Error).message}`);
        return;
      }
    }
    pause(100);
  }
}

/** Starts a fresh server. Stop it when done; it is deleted with its data. */
export async function startPostgres(bin: string): Promise<Postgres> {
  const dir = mkdtempSync(join(tmpdir(), "checkout-pg-"));
  const data = join(dir, "data");
  const port = await freePort();
  try {
    run(join(bin, "initdb"), ["--pgdata", data, "--username", "postgres", "--auth", "trust", "--no-sync", "--encoding", "UTF8", "--locale", "C"]);
    // On Windows it listens on no socket file unless told to.
    const socket = windows ? "" : `-k '${dir}'`;
    const options = `-p ${port} ${socket} -c listen_addresses=127.0.0.1 -c fsync=off -c synchronous_commit=off -c full_page_writes=off`;
    start(bin, data, join(dir, "log"), options);
  } catch (error) {
    // A server that started but did not answer in time is stopped too.
    try {
      end(bin, data, serverId(data));
      remove(dir);
    } catch (cleanup) {
      console.warn(`could not clean up after it: ${(cleanup as Error).message}`);
    }
    throw error;
  }
  const pid = serverId(data);
  const url = (database: string) => `postgres://postgres@127.0.0.1:${port}/${database}`;
  const psql = (database: string, args: string[]) =>
    run(join(bin, "psql"), ["--no-psqlrc", "--quiet", "--set", "ON_ERROR_STOP=1", "--dbname", url(database), ...args]);
  let stopped = false;
  return {
    url,
    createDatabase(name) {
      psql("postgres", ["--command", `CREATE DATABASE "${name}"`]);
      const migrations = join(DB, name, "migrations");
      for (const file of readdirSync(migrations).filter((f) => f.endsWith(".sql")).sort()) {
        psql(name, ["--single-transaction", "--file", join(migrations, file)]);
      }
    },
    stop() {
      if (stopped) return;
      stopped = true;
      try {
        end(bin, data, pid);
      } finally {
        remove(dir);
      }
    },
  };
}
