// The name that a record has for a SQLite database's file.

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { databaseOf } from "../src/sqlite.ts";

test("a file is named by its path, and one of the service's own by where it is in it", (t) => {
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
  assert.equal(databaseOf(file), "shop.sqlite3");
  assert.equal(databaseOf("file:shop.sqlite3"), "shop.sqlite3");
});

test("a database in memory has no file", () => {
  for (const name of [undefined, null, "", ":memory:", "file::memory:?mode=memory"]) assert.equal(databaseOf(name), ":memory:");
});
