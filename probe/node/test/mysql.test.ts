// How a statement for MySQL or MariaDB is recorded. The drivers themselves are
// tried in the conformance suite, on real servers.

import { test } from "node:test";
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { findMysql, statementOf, type MysqlProbe } from "../src/mysql.ts";

test("whitespace outside quotes is one space, and quoted text stays", () => {
  for (const [text, kept] of [
    ["  SELECT\n  *\tFROM orders \n", "SELECT * FROM orders"],
    ["SELECT 'a  b',  \"c  d\", `e  f`", "SELECT 'a  b', \"c  d\", `e  f`"],
    ["SELECT 'it''s  a',  'it\\'s  b'", "SELECT 'it''s  a', 'it\\'s  b'"],
    ["SELECT 'a\\\\'  ,  'b  c'", "SELECT 'a\\\\' , 'b  c'"],
    ["SELECT `a\\`  ,  `b`", "SELECT `a\\` , `b`"],
    ["SELECT  'never  ended", "SELECT 'never  ended"],
  ]) {
    assert.equal(statementOf(text!), kept);
  }
});

test("a quoted text can be as long as a statement", () => {
  for (const long of ["a  ".repeat(4 << 20), "\\'  ".repeat(3 << 20), "''  ".repeat(3 << 20)]) {
    // `equal` would print both.
    assert.ok(statementOf(`SELECT  '${long}'`) === `SELECT '${long}'`);
  }
});

test("a quote that never ends takes no longer", () => {
  const json = '\\"a\\":  \\"b\\",'.repeat(100_000);
  const began = performance.now();
  statementOf(`-- don't\nINSERT INTO t VALUES ('{${json}}')`);
  assert.ok(performance.now() - began < 2000);
});

test("a service's own emitters are left as they are", () => {
  const { init } = EventEmitter as unknown as { init: unknown };
  try {
    findMysql({} as MysqlProbe);
    class Shop extends EventEmitter {
      query() {
        return "asked";
      }
      addCommand() {
        return "added";
      }
      getConnection(callback: () => void) {
        return callback;
      }
    }
    const { query, addCommand, getConnection } = Shop.prototype;
    const shop = new Shop();
    assert.deepEqual([shop.query, shop.addCommand, shop.getConnection], [query, addCommand, getConnection]);
    // Not made by a class at all.
    assert.doesNotThrow(() => EventEmitter.call(Object.create(null)));
  } finally {
    Object.assign(EventEmitter, { init });
  }
});
