// Patching a library when the service loads it, before the service's own
// code sees it, whether the service `require`s it or `import`s it.
//
// `module.registerHooks` (Node.js 22.15 and later) sees both: when the
// library's name resolves, the hook requires it from where the service
// asked for it (an import of a CommonJS package shares the require cache)
// and patches it. Earlier Node.js has no synchronous hook for imports, so
// there only `require` is seen, through `Module._load`.
//
// Only the library's own name is matched, or that name as Next.js links it,
// as services and the libraries over them (ORMs, query builders) load it,
// not a path inside it. The hook loads the library when its name resolves,
// which can be a little before the service would have run it.

import Module, { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

/** `load` gives the exports of a file of the library, by its path from the one loaded. */
type Patch = (exports: never, load: (path: string) => never) => void;

const patches = new Map<string, Patch>();
const patched = new WeakSet<object>();
let installed = false;
/** The libraries being loaded to be patched. Others that these load are patched too. */
const resolving = new Set<string>();

/**
 * The library a name stands for. A Next.js build links each package that its
 * bundle leaves out under its name and a hash, as `pg-85b8942e104e8888`.
 */
function library(name: string): string {
  return patches.has(name) ? name : name.replace(/-[0-9a-f]{16}$/, "");
}

// A loader that a service runs under (tsx) takes over how `require` runs a
// file, and turns an ES module into a CommonJS one: another copy than the one
// an import gets. So the probe requires with Node.js's own ways, as they were
// before the loader came.
type Extensions = Record<string, unknown>;
const extensions = (Module as unknown as { _extensions: Extensions })._extensions;
const own: Extensions = { ...extensions };

function replaceExtensions(wanted: Extensions): void {
  for (const key of Object.keys(extensions)) delete extensions[key];
  Object.assign(extensions, wanted);
}

function requireFrom(from: string, specifier: string): unknown {
  const theirs = { ...extensions };
  replaceExtensions(own);
  try {
    return createRequire(from)(specifier);
  } finally {
    replaceExtensions(theirs);
  }
}

function apply(name: string, exports: unknown, file: () => string): void {
  const patch = patches.get(name);
  // A library can be a class or a function, with the rest as its properties.
  if (!patch || exports === null || (typeof exports !== "object" && typeof exports !== "function") || patched.has(exports)) return;
  patched.add(exports);
  try {
    const load = (path: string) => requireFrom(file(), fileURLToPath(new URL(path, file()))) as never;
    patch(exports as never, load);
  } catch (e) {
    process.emitWarning(`the Spul service probe could not instrument ${name}: ${String(e)}`);
  }
}

function install(): void {
  if (installed) return;
  installed = true;
  const registerHooks = (Module as unknown as { registerHooks?: (hooks: object) => void }).registerHooks;
  if (typeof registerHooks === "function") {
    registerHooks({
      resolve(specifier: string, context: { parentURL?: string }, next: (s: string, c: unknown) => unknown) {
        const resolved = next(specifier, context);
        const name = library(specifier);
        if (!resolving.has(name) && patches.has(name)) {
          resolving.add(name);
          try {
            const from = context.parentURL ?? pathToFileURL(`${process.cwd()}/`).href;
            apply(name, requireFrom(from, specifier), () => (resolved as { url: string }).url);
          } catch {
            // Not loadable by require (an ES module only): left as it is.
          } finally {
            resolving.delete(name);
          }
        }
        return resolved;
      },
    });
    return;
  }
  const M = Module as unknown as { _load: (request: string, ...rest: unknown[]) => unknown };
  const load = M._load;
  M._load = function (this: unknown, request: string, ...rest: unknown[]) {
    const exports = load.call(this, request, ...rest);
    const name = library(request);
    if (patches.has(name)) {
      const resolve = (Module as unknown as { _resolveFilename: (request: string, ...rest: unknown[]) => string })._resolveFilename;
      apply(name, exports, () => pathToFileURL(resolve(request, ...rest)).href);
    }
    return exports;
  };
}

/** Calls `patch` with library `name`'s exports once, when the service first loads it. */
export function onModule<T>(name: string, patch: (exports: T, load: <F>(path: string) => F) => void): void {
  patches.set(name, patch as unknown as Patch);
  install();
}
