// Runs a suite's files with `node --test`, for the npm scripts: npm runs
// those with sh, or with cmd.exe on Windows, and the two set and read
// variables differently.
//
//   node run-suite.ts [NAME=value]... <node --test options and files>...
//
// A suite that records its tapes (SPUL_RECORD_TAPES) runs its files one at a
// time: a daemon that records forgets the snapshots that an earlier one saved.
import { spawn } from "node:child_process";
import { isMain } from "./main.ts";

/** The arguments and the environment of the `node` to run. */
export function suiteRun(given: string[], inherited: NodeJS.ProcessEnv): { args: string[]; env: NodeJS.ProcessEnv } {
  const env = { ...inherited };
  const args = [...given];
  for (let set; (set = /^(\w+)=(.*)$/s.exec(args[0] ?? "")); args.shift()) env[set[1]!] = set[2]!;
  return { args: ["--test", ...(env["SPUL_RECORD_TAPES"] ? ["--test-concurrency=1"] : []), ...args], env };
}

if (isMain(import.meta.url)) {
  const { args, env } = suiteRun(process.argv.slice(2), process.env);
  const child = spawn(process.execPath, args, { env, stdio: "inherit" });
  // Stopping this stops the tests, as it did when npm ran them itself.
  for (const signal of ["SIGINT", "SIGTERM"] as const) process.on(signal, () => child.kill(signal));
  child.on("exit", (code) => (process.exitCode = code ?? 1));
}
