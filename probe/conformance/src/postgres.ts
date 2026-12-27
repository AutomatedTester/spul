// A throwaway Postgres server for the query checks: a fresh cluster in a
// temporary directory, on a free port, deleted when stopped.
//
// Postgres is found through SPUL_POSTGRES_BIN (its bin directory), then
// `pg_config --bindir`, then /usr/lib/postgresql/<version>/bin, or
// PostgreSQL\<version>\bin in Windows's Program Files. It will not run as
// root.

import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const windows = process.platform === "win32";

/** The bin directory of a usable Postgres, or why there is none. */
export function findPostgres(): { bin: string } | { missing: string } {
  if (process.getuid?.() === 0) return { missing: "Postgres will not run as root" };
  const candidates: string[] = [];
  const given = process.env["SPUL_POSTGRES_BIN"];
  if (given) candidates.push(given);
  const config = spawnSync("pg_config", ["--bindir"], { encoding: "utf8" });
  if (config.status === 0) candidates.push(config.stdout.trim());
  const lib = windows ? join(process.env["ProgramFiles"] ?? "", "PostgreSQL") : "/usr/lib/postgresql";
  if (existsSync(lib)) {
    const versions = readdirSync(lib).filter((v) => /^\d+$/.test(v)).sort((a, b) => Number(b) - Number(a));
    candidates.push(...versions.map((v) => join(lib, v, "bin")));
  }
  const bin = candidates.find((dir) => ["initdb", "pg_ctl"].every((p) => existsSync(join(dir, windows ? `${p}.exe` : p))));
  return bin ? { bin } : { missing: "no Postgres found: set SPUL_POSTGRES_BIN to its bin directory" };
}

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() => (typeof address === "object" && address ? resolve(address.port) : reject(new Error("no port"))));
    });
  });
}

function run(program: string, args: string[], stdio: "pipe" | "ignore" = "pipe"): string {
  const result = spawnSync(program, args, { encoding: "utf8", stdio });
  if (result.error) throw new Error(`cannot run ${program}: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`${program} ${args.join(" ")} exited with ${result.status}: ${result.stderr ?? ""}`);
  return result.stdout ?? "";
}

/** Deletes a server's directory. Windows deletes no file that a process of the server's still has open as it ends. */
export function remove(dir: string): void {
  const deadline = Date.now() + 5_000;
  for (;;) {
    try {
      rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 20 });
      return;
    } catch (error) {
      // `maxRetries` does not cover a directory inside it that a process runs
      // in: EBUSY or, from Node.js 24 on, EPERM.
      if (!windows || Date.now() > deadline) throw error;
    }
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
  }
}

export interface Postgres {
  /** The URL of a database on this server. */
  url(database: string): string;
  /** Creates a database and runs `sql` in it. */
  createDatabase(name: string, sql: string): void;
  stop(): void;
}

/**
 * Starts a fresh server. Stop it when done; it is deleted with its data.
 * The port is free when chosen but could be taken before the server
 * binds it, so a server that does not start is tried once more.
 */
export async function startPostgres(bin: string): Promise<Postgres> {
  try {
    return await startOnce(bin);
  } catch {
    return startOnce(bin);
  }
}

async function startOnce(bin: string): Promise<Postgres> {
  const dir = mkdtempSync(join(tmpdir(), "conformance-pg-"));
  const data = join(dir, "data");
  const port = await freePort();
  try {
    run(join(bin, "initdb"), ["--pgdata", data, "--username", "postgres", "--auth", "trust", "--no-sync", "--encoding", "UTF8", "--locale", "C"]);
    // Windows's servers have no socket directory to set.
    const socket = windows ? "" : `-k '${dir}' `;
    const options = `-p ${port} ${socket}-c listen_addresses=127.0.0.1 -c fsync=off -c synchronous_commit=off -c full_page_writes=off`;
    // The server keeps what it is given open, so on Windows a pipe here
    // would not end before it does. What went wrong is in its log.
    run(join(bin, "pg_ctl"), ["--pgdata", data, "--log", join(dir, "log"), "--options", options, "--wait", "start"], "ignore");
  } catch (error) {
    spawnSync(join(bin, "pg_ctl"), ["--pgdata", data, "--mode", "immediate", "--wait", "stop"]);
    const log = existsSync(join(dir, "log")) ? readFileSync(join(dir, "log"), "utf8") : "";
    remove(dir);
    throw new Error(`${(error as Error).message}\n${log}`);
  }
  const url = (database: string) => `postgres://postgres@127.0.0.1:${port}/${database}`;
  const psql = (database: string, args: string[]) =>
    run(join(bin, "psql"), ["--no-psqlrc", "--quiet", "--set", "ON_ERROR_STOP=1", "--dbname", url(database), ...args]);
  let stopped = false;
  return {
    url,
    createDatabase(name, sql) {
      psql("postgres", ["--command", `CREATE DATABASE "${name}"`]);
      psql(name, ["--single-transaction", "--command", sql]);
    },
    stop() {
      if (stopped) return;
      stopped = true;
      try {
        run(join(bin, "pg_ctl"), ["--pgdata", data, "--mode", "immediate", "--wait", "stop"]);
      } finally {
        remove(dir);
      }
    },
  };
}
