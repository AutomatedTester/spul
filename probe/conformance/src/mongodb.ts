// A throwaway MongoDB server for the checks of its drivers: a replica set of
// one, as Spul starts one, on a free port.
//
// It is `mongod` on the PATH, or what SPUL_MONGOD names.

import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { MongoClient } from "mongodb";
import { remove } from "./postgres.ts";
import { freePort } from "./redis.ts";

/** The program to start, or why there is none. */
export function findMongodb(): { program: string } | { missing: string } {
  const program = process.env["SPUL_MONGOD"] || "mongod";
  const found = spawnSync(program, ["--version"], { encoding: "utf8" });
  return found.status === 0 ? { program } : { missing: "no MongoDB found: put mongod on the PATH, or set SPUL_MONGOD to it" };
}

export interface Mongodb {
  /** Its host and port, as a probe names it. */
  address: string;
  /** The URL of one of its databases. */
  url(database: string): string;
  /** Asks `database` something, or else its `admin` one. */
  admin(command: object, database?: string): Promise<Record<string, unknown>>;
  stop(): Promise<void>;
}

/** Starts a server. */
export async function startMongodb(program: string): Promise<Mongodb> {
  const dir = mkdtempSync(join(tmpdir(), "spul-mongodb-"));
  const address = `127.0.0.1:${await freePort()}`;
  const args = ["--dbpath", dir, "--port", address.split(":")[1]!, "--bind_ip", "127.0.0.1", "--replSet", "spul", "--wiredTigerCacheSizeGB", "0.25"];
  // Else it leaves a socket in /tmp, but for Windows, which has none.
  if (process.platform !== "win32") args.push("--nounixsocket");
  const child = spawn(program, [...args, "--setParameter", "enableTestCommands=1"], { stdio: ["ignore", "pipe", "inherit"] });
  let said = "";
  child.stdout.on("data", (chunk: Buffer) => (said = (said + String(chunk)).slice(-10_000)));
  const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
  const client = new MongoClient(`mongodb://${address}/?directConnection=true`, { serverSelectionTimeoutMS: 30_000 });
  const admin = (command: object, database = "admin") => client.db(database).command(command);
  try {
    await Promise.race([client.connect(), exited.then(() => Promise.reject(new Error(`MongoDB did not start:\n${said}`)))]);
    await admin({ replSetInitiate: { _id: "spul", members: [{ _id: 0, host: address }] } });
    while (!(await admin({ hello: 1 }))["isWritablePrimary"]) await new Promise((resolve) => setTimeout(resolve, 10));
  } catch (error) {
    child.kill("SIGKILL");
    throw error;
  }
  const stop = async () => {
    await client.close();
    child.kill("SIGKILL");
    await exited;
    remove(dir);
  };
  return { address, url: (database) => `mongodb://${address}/${database}`, admin, stop };
}
