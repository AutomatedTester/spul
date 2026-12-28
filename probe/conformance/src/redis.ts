// A throwaway Redis server for the queue checks: empty, on a free port, and
// keeping nothing on disk.
//
// It is `redis-server` on the PATH, or what SPUL_REDIS_SERVER names. Redis has
// no build of its own for Windows; one that works alike will do.

import { spawn, spawnSync, type ChildProcessWithoutNullStreams } from "node:child_process";
import { connect, createServer } from "node:net";
import { tmpdir } from "node:os";

/** The program to start, or why there is none. */
export function findRedis(): { program: string } | { missing: string } {
  const program = process.env["SPUL_REDIS_SERVER"] || "redis-server";
  const found = spawnSync(program, ["--version"], { encoding: "utf8" });
  return found.status === 0 ? { program } : { missing: "no Redis found: put redis-server on the PATH, or set SPUL_REDIS_SERVER to it" };
}

export interface Redis {
  /** The URL of one of its 256 databases. */
  url(database: number): string;
  stop(): void;
}

/** What the server at `port` answers to a command. */
export function command(port: number, text: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const socket = connect(port, "127.0.0.1", () => socket.write(`${text}\r\n`));
    socket.once("data", (data) => {
      resolve(data.toString());
      socket.destroy();
    });
    socket.once("error", reject);
  });
}

/** A port that nothing listens on. */
export function freePort(): Promise<number> {
  return new Promise<number>((resolve, reject) => {
    const server = createServer().once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() => (typeof address === "object" && address ? resolve(address.port) : reject(new Error("no port"))));
    });
  });
}

export interface Start {
  /** More of its arguments, asked for at each try. */
  more?: () => Promise<string[]>;
  /** Where its port comes from. */
  port?: () => Promise<number>;
}

/** How often Redis is started, when something else takes its port each time. */
const TRIES = 5;

/** What Redis says when it cannot have a port. The system's own reason, which comes with it, differs. */
const TAKEN = /listening socket|failed listening on port|in use/i;

/**
 * Starts a server. Its port is free when chosen but could be taken before the
 * server has it, so one that finds it in use is started again on another.
 */
export async function startRedis(program: string, { more = async () => [], port: next = freePort }: Start = {}): Promise<Redis> {
  for (let tries = 1; ; tries++) {
    const port = await next();
    const child = spawn(program, ["--port", String(port), "--bind", "127.0.0.1", "--save", "", "--appendonly", "no", "--databases", "256", ...(await more())], { cwd: tmpdir() });
    const failed = await started(child);
    if (failed === undefined) return { url: (database) => `redis://127.0.0.1:${port}/${database}`, stop: () => void child.kill() };
    if (tries === TRIES || !TAKEN.test(failed)) throw new Error(`Redis did not start:\n${failed}`);
  }
}

/**
 * Waits until the server says that it is ready, or gives what it said instead.
 * Its port does not tell: another server may be the one that answers there.
 */
function started(child: ChildProcessWithoutNullStreams): Promise<string | undefined> {
  return new Promise((resolve) => {
    let said = "";
    const late = setTimeout(() => {
      child.kill();
      resolve(`${said}It was not ready after 10 s.`);
    }, 10_000);
    const done = (failed?: string) => {
      clearTimeout(late);
      resolve(failed);
    };
    const hear = (chunk: Buffer) => {
      said += chunk;
      if (said.includes("Ready to accept connections")) done();
    };
    child.stdout.on("data", hear);
    child.stderr.on("data", hear);
    child.once("error", (error) => done(error.message));
    child.once("close", () => done(said));
  });
}
