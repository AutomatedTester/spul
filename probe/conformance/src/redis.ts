// A throwaway Redis server for the queue checks: empty, on a free port, and
// keeping nothing on disk.
//
// It is `redis-server` on the PATH, or what SPUL_REDIS_SERVER names. Redis has
// no build of its own for Windows; one that works alike will do.

import { spawn, spawnSync } from "node:child_process";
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

/** Whether a server answers at `port`. */
function answers(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = connect(port, "127.0.0.1", () => socket.write("PING\r\n"));
    socket.once("data", (data) => {
      resolve(data.toString().startsWith("+PONG"));
      socket.destroy();
    });
    socket.once("error", () => resolve(false));
  });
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

export async function startRedis(program: string, { more = async () => [], port: next = freePort }: Start = {}): Promise<Redis> {
  const port = await next();
  const child = spawn(program, ["--port", String(port), "--bind", "127.0.0.1", "--save", "", "--appendonly", "no", "--databases", "256", ...(await more())], { cwd: tmpdir() });
  let said = "";
  child.stdout.on("data", (chunk) => (said += chunk));
  child.stderr.on("data", (chunk) => (said += chunk));
  for (let tries = 0; !(await answers(port)); tries++) {
    if (tries > 200 || child.exitCode !== null) {
      child.kill();
      throw new Error(`Redis did not start:\n${said}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  return { url: (database) => `redis://127.0.0.1:${port}/${database}`, stop: () => void child.kill() };
}
