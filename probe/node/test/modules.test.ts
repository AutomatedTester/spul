// The probe patches a library when the service loads it, whether by
// `require` or by `import`.

import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const modules = new URL("../src/modules.ts", import.meta.url).href;

function app(t: { after(fn: () => void): void }, main: string, source: string, alias?: string): string {
  const dir = mkdtempSync(join(tmpdir(), "probe-modules-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const lib = join(dir, "node_modules", "lib");
  mkdirSync(lib, { recursive: true });
  writeFileSync(join(lib, "package.json"), JSON.stringify({ name: "lib", main: "index.js" }));
  writeFileSync(join(lib, "index.js"), "exports.Thing = class Thing {};\n");
  if (alias) symlinkSync(lib, join(dir, "node_modules", alias), "junction");
  writeFileSync(
    join(dir, "probe.mjs"),
    `import { onModule } from ${JSON.stringify(modules)};\n` +
      `onModule("lib", (lib) => { lib.Thing.prototype.patched = true; lib.Thing.patches = (lib.Thing.patches ?? 0) + 1; });\n`,
  );
  writeFileSync(join(dir, main), source);
  return execFileSync(process.execPath, ["--import", pathToFileURL(join(dir, "probe.mjs")).href, join(dir, main)], {
    encoding: "utf8",
  }).trim();
}

test("a library the service imports is patched before the service runs", (t) => {
  assert.equal(app(t, "app.mjs", `import { Thing } from "lib";\nconsole.log(new Thing().patched);\n`), "true");
});

test("a library the service requires is patched before the service runs", (t) => {
  assert.equal(app(t, "app.cjs", `const { Thing } = require("lib");\nconsole.log(new Thing().patched);\n`), "true");
});

test("a library loaded twice is patched once", (t) => {
  const source = `import { Thing } from "lib";\nimport { createRequire } from "node:module";\nconst again = createRequire(import.meta.url)("lib");\nconsole.log(again.Thing === Thing, Thing.patches);\n`;
  assert.equal(app(t, "app.mjs", source), "true 1");
});

// Next.js links a package that its bundle leaves out under its name and a
// hash of where it is, and loads it by that.
const linked = "lib-85b8942e104e8888";

test("a library is patched under the name that Next.js's build gives it", (t) => {
  assert.equal(app(t, "app.mjs", `import { Thing } from "${linked}";\nconsole.log(Thing.patches);\n`, linked), "1");
  assert.equal(app(t, "app.cjs", `const { Thing } = require("${linked}");\nconsole.log(Thing.patches);\n`, linked), "1");
});

test("a library whose name only starts the same is left alone", (t) => {
  const other = "lib-extras";
  assert.equal(app(t, "app.mjs", `import { Thing } from "${other}";\nconsole.log(Thing.patches);\n`, other), "undefined");
});
