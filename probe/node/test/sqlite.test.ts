// The name that a record has for a SQLite database's file.

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { databaseOf } from "../src/sqlite.ts";

test("a file is named by its path, with its links followed", (t) => {
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), "spul-name-")));
  const before = process.cwd();
  t.after(() => {
    process.chdir(before);
    rmSync(dir, { recursive: true, force: true });
  });
  const file = join(dir, "shop.sqlite3");
  writeFileSync(file, "");
  assert.equal(databaseOf(file), file);
  assert.equal(databaseOf(pathToFileURL(file).href), file);
  assert.equal(databaseOf(`${pathToFileURL(file).href}?mode=ro`), file);
  process.chdir(dir);
  assert.equal(databaseOf("shop.sqlite3"), file);
  assert.equal(databaseOf("file:shop.sqlite3"), file);
  // Before the service has made it.
  assert.equal(databaseOf("./new.sqlite3"), join(dir, "new.sqlite3"));
  symlinkSync(dir, join(dir, "link"), "junction");
  assert.equal(databaseOf(join(dir, "link", "new.sqlite3")), join(dir, "new.sqlite3"));
});

test("a database in memory has no file", () => {
  for (const name of [undefined, null, "", ":memory:", "file::memory:?mode=memory"]) assert.equal(databaseOf(name), ":memory:");
});
