import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { commands, patched, patchOf, withPatch } from "../scripts/versions.ts";

const root = fileURLToPath(new URL("../../..", import.meta.url));

function shop(stack: string, lockfile: string, run: (root: string) => void): void {
  const dir = mkdtempSync(join(tmpdir(), "spul-versions-"));
  try {
    mkdirSync(join(dir, `examples/shop-${stack}`), { recursive: true });
    writeFileSync(join(dir, `examples/shop-${stack}`, lockfile), "");
    run(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

for (const which of patched) {
  for (const stack of withPatch(which)) {
    const patch = patchOf(which, stack);

    // A change to a shop that its patch no longer fits fails here, on the pull
    // request that makes it, and not the night after.
    test(`${which}/${stack}.patch still fits the shop`, (t) => {
      if (!existsSync(join(root, `examples/shop-${stack}`))) return t.skip(`there is no examples/shop-${stack} yet`);
      const { status, stderr } = spawnSync("git", ["apply", "--check", patch], { cwd: root, encoding: "utf8" });
      assert.equal(status, 0, stderr);
    });

    // Spul refuses an input that is not there. The file's directory can be one.
    test(`spul.toml names no file that ${which}/${stack}.patch deletes`, () => {
      const gone = [...readFileSync(patch, "utf8").matchAll(/^--- a\/(.+)\r?\n\+\+\+ \/dev\/null/gm)].map((m) => m[1]!);
      const config = readFileSync(join(root, "spul.toml"), "utf8");
      assert.deepEqual(gone.filter((file) => config.includes(`"${file}"`)), []);
    });
  }
}

test("the previous version is the patch, then a lockfile for it", () => {
  shop("django", "uv.lock", (dir) => {
    const [patch, lock] = commands(dir, "previous", "django");
    assert.deepEqual([patch!.dir, patch!.command.slice(0, 2)], [dir, ["git", "apply"]]);
    assert.deepEqual(lock, { dir: join(dir, "examples/shop-django"), command: ["uv", "lock"] });
  });
});

test("the Rails and Django shops run on MySQL too, by a patch", () => {
  assert.deepEqual(withPatch("mysql"), ["django", "rails"]);
  shop("rails", "Gemfile.lock", (dir) => {
    const [patch, lock] = commands(dir, "mysql", "rails");
    assert.deepEqual([patch!.dir, patch!.command], [dir, ["git", "apply", patchOf("mysql", "rails")]]);
    assert.deepEqual(lock!.command, ["bundle", "lock"]);
  });
});

test("a stack without a patch has no previous version", () => {
  shop("vue", "yarn.lock", (dir) => assert.throws(() => commands(dir, "previous", "vue"), /no previous\/vue\.patch/));
});

test("the newest versions are those the project's own package manager finds", () => {
  shop("rails", "Gemfile.lock", (dir) => assert.deepEqual(commands(dir, "newest", "rails").map((c) => c.command), [["bundle", "lock", "--update"]]));
});

test("a framework that its starter pins is moved by name", () => {
  shop("next", "pnpm-lock.yaml", (dir) =>
    assert.deepEqual(commands(dir, "newest", "next")[0]!.command, ["pnpm", "update", "--lockfile-only", "--latest", "next", "eslint-config-next", "react", "react-dom"]),
  );
});
