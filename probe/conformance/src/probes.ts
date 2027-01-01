// The probes the suite checks, and how each loads into a service: the
// same small service, written in each probe's language, with the probe
// loaded the way Spul loads it (spec/services.md, "What Spul sets in a
// service").

import { existsSync } from "node:fs";
import { delimiter } from "node:path";
import { fileURLToPath } from "node:url";
import { missingRuby, ruby as interpreterOfRuby } from "./ruby.ts";

export interface ProbeUnderTest {
  /** What the suite calls it: the runtime, and the library it serves with where that is not the standard one. */
  name: string;
  /** The runtime, as `[services]` names it. */
  runtime: string;
  /** The program and arguments that start the fixture service. */
  start: string[];
  /** Whether the fixture answers `/query`, with a Postgres driver the probe records. */
  queries: boolean;
  /** Whether its clients all go through Spul's proxy, and it refuses other connections to other machines. */
  outside?: boolean;
  /** Why this machine cannot run it, for one that may be skipped. */
  missing?: string | false;
  /** The variables that load the probe, given the service's own. */
  load(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv;
}

const fixtures = new URL("../fixtures/", import.meta.url);

/** The Node.js probe, as built: `--import` of its URL added to `NODE_OPTIONS`. */
export const node: ProbeUnderTest = {
  name: "node",
  runtime: "node",
  queries: true,
  outside: true,
  start: [process.execPath, fileURLToPath(new URL("node/app.mjs", fixtures))],
  load(env) {
    const probe = import.meta.resolve("@spul/probe-node/probe");
    const options = [env.NODE_OPTIONS, `--import=${JSON.stringify(probe)}`].filter(Boolean).join(" ");
    return { ...env, NODE_OPTIONS: options };
  },
};

/** The same in an app on Express, whose own code runs in front of the suite's paths. */
export const express: ProbeUnderTest = {
  ...node,
  name: "node (express)",
  start: [process.execPath, fileURLToPath(new URL("../samples/express/conformance/service.ts", import.meta.url))],
};

/** The same in an app on NestJS. */
export const nest: ProbeUnderTest = {
  ...node,
  name: "node (nest)",
  start: [process.execPath, fileURLToPath(new URL("../samples/nest/conformance/dist/conformance/service.js", import.meta.url))],
};

/** The Python probe's directory, holding `sitecustomize.py`, put first on `PYTHONPATH`. */
function loadPython(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const probe = fileURLToPath(new URL("../../python/src", import.meta.url));
  const path = [probe, env.PYTHONPATH].filter(Boolean).join(delimiter);
  return { ...env, PYTHONPATH: path };
}

/** The Python probe in a service on the standard library's `http.server`. */
export const python: ProbeUnderTest = {
  name: "python",
  runtime: "python",
  queries: false,
  outside: true,
  start: [process.env.SPUL_PYTHON ?? "python3", fileURLToPath(new URL("python/app.py", fixtures))],
  load: loadPython,
};

/**
 * The Python probe in a service on aiohttp, run by the interpreter of the
 * environment the Python probe's build makes (probe/python/.venv).
 */
const interpreter = process.platform === "win32" ? "Scripts/python.exe" : "bin/python";
/** The interpreter of the environment in `dir`, which `target` builds. */
function venv(dir: string, target: string): string {
  const python = fileURLToPath(new URL(`${dir}/.venv/${interpreter}`, import.meta.url));
  if (!existsSync(python)) throw new Error(`no ${python}: make it with \`spul build ${target}\``);
  return python;
}
export const venvPython = venv("../../python", "py:spul-probe");

export const pythonAiohttp: ProbeUnderTest = {
  name: "python (aiohttp)",
  runtime: "python",
  queries: true,
  outside: true,
  start: [venvPython, fileURLToPath(new URL("python-aiohttp/app.py", fixtures))],
  load: loadPython,
};

/** The Python probe in a FastAPI service on uvicorn, in the same environment. */
export const pythonFastapi: ProbeUnderTest = {
  name: "python (FastAPI)",
  runtime: "python",
  queries: true,
  outside: true,
  start: [venvPython, fileURLToPath(new URL("python-fastapi/app.py", fixtures))],
  load: loadPython,
};

/** The Python probe in a Django service behind waitress, in the same environment. */
export const pythonDjango: ProbeUnderTest = {
  name: "python (Django)",
  runtime: "python",
  queries: true,
  outside: true,
  start: [venvPython, fileURLToPath(new URL("python-django/app.py", fixtures))],
  load: loadPython,
};

/** The Ruby probe in a service on Puma: its directory first on `RUBYLIB`, and `-r` in `RUBYOPT`. */
export const ruby: ProbeUnderTest = {
  name: "ruby",
  runtime: "ruby",
  queries: true,
  outside: true,
  missing: missingRuby(),
  start: [interpreterOfRuby, fileURLToPath(new URL("ruby/app.rb", fixtures))],
  load(env) {
    const probe = fileURLToPath(new URL("../../ruby/lib", import.meta.url));
    return {
      ...env,
      RUBYLIB: [probe, env.RUBYLIB].filter(Boolean).join(delimiter),
      RUBYOPT: [env.RUBYOPT, "-rspul_probe"].filter(Boolean).join(" "),
    };
  },
};

/** The same in an app on Flask behind waitress, in the app's own environment. */
export const flask: ProbeUnderTest = {
  name: "python (Flask)",
  runtime: "python",
  queries: true,
  outside: true,
  start: [venv("../samples/flask", "py:sample-flask"), fileURLToPath(new URL("../samples/flask/conformance/service.py", import.meta.url))],
  load: loadPython,
};

export const probes: ProbeUnderTest[] = [node, express, nest, python, pythonAiohttp, pythonFastapi, pythonDjango, flask, ruby];
