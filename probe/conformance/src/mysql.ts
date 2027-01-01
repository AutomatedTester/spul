// Throwaway MySQL and MariaDB servers for the query checks: each new, in a
// temporary directory, on a free port, deleted when stopped.
//
// Each is found through SPUL_MYSQL_BIN or SPUL_MARIADB_BIN, the directory of
// its server, then on the PATH, then where the systems' packages put it.
// Neither will run as root.

import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { remove } from "./postgres.ts";
import { freePort } from "./redis.ts";

const windows = process.platform === "win32";
const exe = windows ? ".exe" : "";

export type Engine = "mysql" | "mariadb";

/** The server to start, or why there is none. */
export function findMysql(engine: Engine): { program: string } | { missing: string } {
  if (process.getuid?.() === 0) return { missing: `${engine} will not run as root` };
  const variable = engine === "mysql" ? "SPUL_MYSQL_BIN" : "SPUL_MARIADB_BIN";
  const given = process.env[variable];
  const installed = windows ? join(process.env["ProgramFiles"] ?? "", engine === "mysql" ? "MySQL" : "") : "";
  const versions = windows && existsSync(installed) ? readdirSync(installed).filter((name) => /^(MySQL Server|MariaDB) /.test(name)) : [];
  const dirs = given ? [given] : [...(process.env["PATH"] ?? "").split(delimiter), "/usr/sbin", ...versions.map((name) => join(installed, name, "bin"))];
  for (const dir of dirs) {
    for (const name of engine === "mysql" ? ["mysqld"] : ["mariadbd", "mysqld"]) {
      const program = join(dir, name + exe);
      if (!existsSync(program)) continue;
      const { stdout } = spawnSync(program, ["--no-defaults", "--version"], { encoding: "utf8" });
      if (stdout && stdout.includes("MariaDB") === (engine === "mariadb")) return { program: realpathSync(program) };
    }
  }
  return { missing: `no ${engine} found: set ${variable} to the directory of its server` };
}

export interface Mysql {
  port: number;
  stop(): Promise<void>;
}

/** Starts a new server, whose user `spul` has no password. One that does not start, as when its port was taken, is tried once more. */
export async function startMysql(engine: Engine, program: string): Promise<Mysql> {
  try {
    return await startOnce(engine, program);
  } catch {
    return startOnce(engine, program);
  }
}

async function startOnce(engine: Engine, program: string): Promise<Mysql> {
  const dir = mkdtempSync(join(tmpdir(), "conformance-my-"));
  const [data, log, users] = [join(dir, "data"), join(dir, "log.err"), join(dir, "users.sql")];
  const base = dirname(dirname(program));
  let server: ChildProcess | undefined;
  const stop = async () => {
    if (server && server.exitCode === null && server.signalCode === null) {
      const gone = new Promise((resolve) => server!.once("exit", resolve));
      server.kill("SIGKILL");
      await gone;
    }
    remove(dir);
  };
  try {
    const script = ["bin", "scripts"].map((sub) => join(base, sub, `mariadb-install-db${exe}`)).find(existsSync);
    const [creator, args] =
      engine === "mysql"
        ? [program, ["--no-defaults", `--basedir=${base}`, "--initialize-insecure"]]
        : [script ?? "mariadb-install-db", windows ? [] : ["--no-defaults", `--basedir=${base}`, "--auth-root-authentication-method=normal", "--skip-test-db"]];
    const env = { ...process.env, TMPDIR: dir, TMP: dir, TEMP: dir };
    const made = spawnSync(creator, [...args, `--datadir=${data}`], { encoding: "utf8", env });
    if (made.status !== 0) throw new Error(`${creator} failed: ${made.error?.message ?? ""}${made.stdout}${made.stderr}`);
    writeFileSync(users, "CREATE USER 'spul'@'%';\nGRANT ALL ON *.* TO 'spul'@'%' WITH GRANT OPTION;\n");
    const port = await freePort();
    const options = ["--no-defaults", `--basedir=${base}`, `--datadir=${data}`, `--port=${port}`, `--log-error=${log}`, `--init-file=${users}`, `--pid-file=${join(dir, "pid")}`, `--tmpdir=${dir}`];
    options.push("--socket=sock", "--bind-address=127.0.0.1", "--skip-name-resolve", "--default-time-zone=+00:00", "--sysdate-is-now", "--innodb-flush-log-at-trx-commit=0", "--skip-log-bin", "--loose-mysqlx=OFF");
    // On Windows, MySQL's server runs as the child of another unless told this, and would outlive the one that is ended
    // here. It looks for these very words, so `--loose-` in front of them does nothing.
    if (windows && engine === "mysql") options.push("--no-monitor");
    server = spawn(program, options, { stdio: "ignore" });
    const said = () => (existsSync(log) ? readFileSync(log, "utf8") : "");
    for (const deadline = Date.now() + 60_000; !said().includes("ready for connections"); await sleep(20)) {
      if (server.exitCode !== null || server.signalCode !== null || Date.now() > deadline) throw new Error(`${engine} did not start:\n${said()}`);
    }
    return { port, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}
