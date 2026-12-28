// Starts a fixture service with a probe loaded, as Spul would, and talks
// to it over HTTP. The fixture listens on a port of its own choosing and
// prints `listening <port>` once it does.

import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { request } from "node:http";
import { createInterface } from "node:readline";
import type { TestContext } from "node:test";
import type { ProbeUnderTest } from "./probes.ts";

export interface Response {
  status: number;
  body: string;
}

const windows = process.platform === "win32";

/** The services that were started and not stopped yet. */
const running = new Set<ChildProcess>();

/**
 * Ends a service and every process that it started, as Spul does. One that
 * BullMQ runs a job in never ends by itself once its parent is gone.
 */
function end(child: ChildProcess): void {
  if (!running.delete(child) || child.pid === undefined) return;
  if (windows) {
    // Found by their parent, so while the service still runs.
    if (spawnSync("taskkill", ["/pid", String(child.pid), "/t", "/f"], { stdio: "ignore" }).status !== 0) child.kill();
    return;
  }
  try {
    process.kill(-child.pid, "SIGKILL");
  } catch (error) {
    // None is left, or on macOS only some that have ended already.
    const { code } = error as NodeJS.ErrnoException;
    if (code !== "ESRCH" && code !== "EPERM") throw error;
  }
}

/** Ends a service and waits until it has exited. */
async function stop(child: ChildProcess): Promise<void> {
  // Without an id it never started.
  if (child.pid === undefined || child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
  end(child);
  await exited;
}

// A service leads a process group of its own, so Ctrl-C does not reach it.
process.once("exit", () => running.forEach(end));
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP", "SIGQUIT"] as const) process.once(signal, () => process.exit(1));

export class Service {
  readonly child: ChildProcess;
  readonly port: number;
  readonly output: string[];

  private constructor(child: ChildProcess, port: number, output: string[]) {
    this.child = child;
    this.port = port;
    this.output = output;
  }

  /**
   * Starts the fixture for the test `t`, and ends it with that test, whether
   * it has started by then or not: the suite waits for what it leaves
   * running. `env` holds the probe's variables; with `probe: false` the
   * probe is not loaded at all. One that does not listen within `within_ms`
   * fails, and says what it printed; each suite gives its tests longer.
   */
  static start(t: TestContext, probe: ProbeUnderTest, env: Record<string, string>, options: { probe?: boolean; within_ms?: number } = {}): Promise<Service> {
    const within = options.within_ms ?? 15_000;
    // One that has timed out goes on, and nothing would end what it starts.
    if (t.signal.aborted) return Promise.reject(new Error("the test is over"));
    const base: NodeJS.ProcessEnv = { ...process.env, ...env, PORT: "0" };
    for (const name of ["SPUL_PROBE_URL", "SPUL_PROBE_TOKEN", "SPUL_SERVICE"]) {
      if (!(name in env)) delete base[name];
    }
    const full = options.probe === false ? base : probe.load(base);
    const [program, ...args] = probe.start as [string, ...string[]];
    const child = spawn(program, args, { env: full, stdio: ["ignore", "pipe", "pipe"], detached: !windows });
    running.add(child);
    t.after(() => stop(child));
    const output: string[] = [];
    let late: NodeJS.Timeout;
    const starting = new Promise<Service>((resolve, reject) => {
      late = setTimeout(() => {
        reject(new Error(`the service did not listen within ${within} ms:\n${output.join("\n")}`));
        end(child);
      }, within);
      const lines = createInterface({ input: child.stdout! });
      createInterface({ input: child.stderr! }).on("line", (line) => output.push(line));
      lines.on("line", (line) => {
        output.push(line);
        const m = /^listening (\d+)$/.exec(line);
        if (m) resolve(new Service(child, Number(m[1]), output));
      });
      child.once("exit", (code) => {
        // On Windows nothing leads to its children any more, so they stay.
        if (!windows) end(child);
        running.delete(child);
        reject(new Error(`the service exited (${code}) before listening:\n${output.join("\n")}`));
      });
      child.once("error", reject);
    });
    const started = starting.finally(() => clearTimeout(late));
    // The test may wait for something else first, or be over by then.
    started.catch(() => {});
    return started;
  }

  /** Sends `GET path`, with `headers`, and reads the whole answer. */
  get(path: string, headers: Record<string, string> = {}): Promise<Response> {
    return this.send("GET", path, headers);
  }

  /** Sends `POST path` with `body`. */
  post(path: string, body: string, headers: Record<string, string> = {}): Promise<Response> {
    return this.send("POST", path, headers, body);
  }

  send(method: string, path: string, headers: Record<string, string>, body?: string): Promise<Response> {
    return new Promise((resolve, reject) => {
      const req = request({ host: "127.0.0.1", port: this.port, method, path, headers, agent: false }, (res) => {
        let body = "";
        res.setEncoding("utf8");
        res.on("data", (chunk: string) => (body += chunk));
        res.on("end", () => resolve({ status: res.statusCode ?? 0, body }));
      });
      req.on("error", reject);
      req.end(body);
    });
  }

  /** Ends the service before its test does. */
  stop(): Promise<void> {
    return stop(this.child);
  }
}

/** `answer`, unless the service that is to give it does not start. */
export function unlessFailed<T>(starting: Promise<Service>, answer: Promise<T>): Promise<T> {
  return Promise.race([answer, starting.then(() => answer)]);
}
