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
import { pathToFileURL } from "node:url";

type Patch = (exports: never) => void;

const patches = new Map<string, Patch>();
const patched = new WeakSet<object>();
let installed = false;
let resolving = false;

/**
 * The library a name stands for. A Next.js build links each package that its
 * bundle leaves out under its name and a hash, as `pg-85b8942e104e8888`.
 */
function library(name: string): string {
  return patches.has(name) ? name : name.replace(/-[0-9a-f]{16}$/, "");
}

function apply(name: string, exports: unknown): void {
  const patch = patches.get(name);
  if (!patch || exports === null || typeof exports !== "object" || patched.has(exports)) return;
  patched.add(exports);
  try {
    patch(exports as never);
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
        if (!resolving && patches.has(name)) {
          resolving = true;
          try {
            const from = context.parentURL ?? pathToFileURL(`${process.cwd()}/`).href;
            apply(name, createRequire(from)(specifier));
          } catch {
            // Not loadable by require (an ES module only): left as it is.
          } finally {
            resolving = false;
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
    if (patches.has(name)) apply(name, exports);
    return exports;
  };
}

/** Calls `patch` with library `name`'s exports once, when the service first loads it. */
export function onModule<T>(name: string, patch: (exports: T) => void): void {
  patches.set(name, patch as Patch);
  install();
}
