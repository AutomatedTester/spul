// The throwaway repository a skill's scenario runs in: harness/project.ts.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";
import { config, environment, Project } from "../harness/project.ts";

const repo = resolve(import.meta.dirname, "../../..");
const bin = process.env["SPUL_BIN"];

test("a project is a repository of its own, holding what an adopter's would", (t) => {
  const project = Project.make({ suites: ["discount.e2e.ts"] });
  t.after(() => project.remove());
  assert.equal(project.git("status", "--porcelain"), "");
  assert.equal(project.git("rev-list", "--count", "HEAD"), "1");
  assert.ok(!existsSync(join(project.dir, "Cargo.toml")));
  assert.ok(!existsSync(join(project.dir, "e2e/suite")));
  assert.deepEqual(readdirSync(join(project.dir, "examples/checkout/suite")), ["discount.e2e.ts"]);
  assert.doesNotMatch(project.read("spul.toml"), /cargo:|@spul\/e2e|liveview|component:/);
  assert.match(project.read("spul.toml"), /\[services\.cart\]/);
});

test("a project has the checkout's targets, services and databases, and no others", () => {
  const shop = `[build.targets."py:shop"]\nenv = ["A"]\n\n[services.shop]\ndir = "examples/shop"\n\n[services.shop.env]\nA = "1"\n\n[slices.shop]\nservices = ["shop"]\n
[databases.shop]\nengine = "postgres"\n\n[databases.shop.migrate]\ninputs = ["examples/shop/migrations"]\n\n`;
  const own = readFileSync(join(repo, "spul.toml"), "utf8");
  const kept = config(shop + own);
  assert.doesNotMatch(kept, /shop/);
  for (const table of ["services.cart", "services.pricing", "slices.checkout", "databases.cart", "databases.pricing"]) {
    assert.ok(kept.includes(`[${table}]\n`), table);
  }
});

test("a change to a project stays in it, and in its copies", (t) => {
  const project = Project.make();
  t.after(() => project.remove());
  const page = "examples/checkout/web/src/main.ts";
  project.edit(page, 'el("p", {}, "Your cart is empty.")', 'el("p", {}, "Nothing here yet.")');
  assert.throws(() => project.edit(page, "no such text", ""), /main\.ts holds "no such text" 0 times/);
  const base = project.commit("Reword the empty cart");
  const copy = project.copy();
  t.after(() => copy.remove());
  copy.write("notes.md", "a copy's\n");
  assert.equal(copy.git("rev-parse", "HEAD"), base);
  assert.equal(copy.git("status", "--porcelain"), "?? notes.md");
  assert.equal(project.git("status", "--porcelain"), "");
  assert.match(copy.read(page), /Nothing here yet/);
  assert.doesNotMatch(readFileSync(join(import.meta.dirname, "../web/src/main.ts"), "utf8"), /Nothing here yet/);
});

test("what is built in a project is its own", { skip: existsSync(join(repo, "probe/node/dist")) ? false : "build the probe" }, (t) => {
  const project = Project.make();
  t.after(() => project.remove());
  const copy = project.copy();
  t.after(() => copy.remove());
  for (const { dir } of [project, copy]) {
    for (const path of ["probe/node/dist", "node_modules/@spul/probe-node", "node_modules/@spul/client"]) {
      assert.ok(realpathSync(join(dir, path)).startsWith(realpathSync(dir)), `${path} is outside its project`);
    }
  }
});

test("a project that goes leaves what it links to", { skip: existsSync(join(repo, "node_modules/pg")) ? false : "install the packages" }, async () => {
  const project = Project.make();
  const copy = project.copy();
  for (const { dir } of [project, copy]) assert.ok(existsSync(join(dir, "node_modules/pg/package.json")));
  await project.remove();
  await copy.remove();
  assert.ok(!existsSync(project.dir) && !existsSync(copy.dir));
  assert.ok(existsSync(join(repo, "node_modules/pg/package.json")));
});

test("a project goes when it cannot be made, and when its process is stopped", () => {
  const tmp = mkdtempSync(join(tmpdir(), "checkout-tmp-"));
  try {
    const codes = ["Project.make({ suites: ['nonesuch.e2e.ts'] })"];
    // Windows has no signal that asks: SIGTERM ends a process there and then.
    if (process.platform !== "win32") codes.push("Project.make(); process.kill(process.pid, 'SIGTERM'); setInterval(() => {}, 1000)");
    for (const code of codes) {
      const module = pathToFileURL(join(import.meta.dirname, "../harness/project.ts")).href;
      const { status } = spawnSync(process.execPath, ["--input-type=module", "-e", `const { Project } = await import(${JSON.stringify(module)}); ${code}`], { env: { ...process.env, TMPDIR: tmp, TEMP: tmp, TMP: tmp } });
      assert.equal(status, 1);
      assert.deepEqual(readdirSync(tmp), []);
    }
  } finally {
    rmSync(tmp, { recursive: true });
  }
});

test("a project's own tests are neither reported nor shared out as the ones around it", { skip: bin ? false : "set SPUL_BIN" }, (t) => {
  const before = process.env["NODE_OPTIONS"];
  t.after(() => {
    if (before === undefined) delete process.env["NODE_OPTIONS"];
    else process.env["NODE_OPTIONS"] = before;
  });
  process.env["NODE_OPTIONS"] = "--test-shard=1/2 --no-warnings --test-reporter=spec --test-reporter-destination=stdout";
  assert.equal(environment()["NODE_OPTIONS"], "--no-warnings");
});

test("runs of one second are listed in the order they started", (t) => {
  // Runs are timed to the second, and several can fit in one.
  const project = Project.make({ suites: ["discount.e2e.ts"] });
  t.after(() => project.remove());
  const ids = Array.from({ length: 12 }, (_, i) => `r-1a29f812d02pb9e-${i + 1}`);
  for (const id of ids.toReversed()) {
    project.write(`target/spul/timelines/runs/${id}/run.json`, JSON.stringify({ id, test: "a", outcome: "pass", started_at: "2026-12-22T20:00:01Z" }));
  }
  const id = "r-1a29f812a00pb00-40";
  project.write(`target/spul/timelines/runs/${id}/run.json`, JSON.stringify({ id, test: "a", outcome: "pass", started_at: "2026-12-22T20:00:00Z" }));
  assert.deepEqual(project.runs("a").map((r) => r.id), [id, ...ids]);
});

test("Spul builds and tests a project, and tells its tests' runs apart by commit", { skip: bin ? false : "set SPUL_BIN" }, async (t) => {
  const project = Project.make({ suites: ["discount.e2e.ts"] });
  t.after(() => project.remove());
  const client = await project.client();
  const { items } = await client.call("test.run", { selection: "affected", filter: "npm:@spul/checkout" });
  const names = items.map((i) => i.name).sort();
  assert.deepEqual(names, [
    "@spul/checkout::client: a code below its lowest tier says how much more to spend",
    "@spul/checkout::client: a code the shop does not know is refused by name",
    "@spul/checkout::client: a discount code takes its percentage off before VAT",
  ]);
  if (items.some((i) => i.outcome === "tool_error")) return t.skip("no browser");
  assert.deepEqual(items.map((i) => i.outcome), ["pass", "pass", "pass"], JSON.stringify(items));
  const runs = project.runs("@spul/checkout::client: a discount code takes its percentage off before VAT");
  assert.deepEqual(runs.map((r) => [r.outcome, r.commit]), [["pass", project.git("rev-parse", "HEAD")]]);
});
