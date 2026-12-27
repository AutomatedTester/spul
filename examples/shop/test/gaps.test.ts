import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { buildTables, patches, withUntested, wrong } from "../scripts/gaps.ts";

const root = fileURLToPath(new URL("../../..", import.meta.url));

// A change to a shop that its patch no longer fits fails here, on the pull
// request that makes it. spul.toml names the files as inputs of this package.
for (const stack of withUntested()) {
  test(`the untested change to ${stack} still fits the shop`, (t) => {
    if (!existsSync(join(root, `examples/shop-${stack}`))) return t.skip(`there is no examples/shop-${stack} yet`);
    const { status, stderr } = spawnSync("git", ["apply", "--check", join(patches, `${stack}.patch`)], { cwd: root, encoding: "utf8" });
    assert.equal(status, 0, stderr);
  });
}

test("only the shop's own build is taken from spul.toml", () => {
  const toml = `[build]
all = true

# The shop.
[build.targets."py:shop-django"]
env = ["PGHOST"]

# Its suite.
[build.targets."npm:@spul/shop-django"]
deps = ["py:shop-django"]

[build.targets."npm:shop-django-old"]
env = ["OLD"]

[services.shop-django]
port = 1
`;
  assert.equal(buildTables(toml, "django"), '[build.targets."py:shop-django"]\nenv = ["PGHOST"]\n');
  assert.equal(buildTables(toml, "vue"), "");
});

test("the untested function has to be all that is in the list", () => {
  const left = { line: "when Basket.left (app/models/basket.rb:33) does nothing, all 70 tests that run still pass" };
  const other = { line: "when Basket.quantity (app/models/basket.rb:37) does nothing, all 70 tests that run still pass" };
  const untold = { line: "rb:shop: its tests have not passed on this code, so whether a test checks Basket.left (a.rb:1) is not known" };
  assert.equal(wrong([left]), undefined);
  for (const list of [[], [other], [left, other], [untold]]) assert.ok(wrong(list), JSON.stringify(list));
});
