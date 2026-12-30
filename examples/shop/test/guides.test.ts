// The guides in docs/frameworks/, one for each framework: what they say that
// `spul init` writes is what it writes for the project CI tests.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { test } from "node:test";
import { directory, projects } from "../scripts/frameworks.ts";

const root = resolve(import.meta.dirname, "../../..");
const guides = join(root, "docs/frameworks");
const read = (file: string): string => readFileSync(file, "utf8").replaceAll("\r\n", "\n");

/** The page for each project in the table of supported frameworks. */
const pageOf = (project: string): string => `${project === "sample-nest" ? "nestjs" : project.replace(/^(shop|sample)-/, "")}.md`;

/** What a build or an install leaves in a project, which `spul init` reads
 * nothing of. */
const LEFT = new Set(["node_modules", "dist", "tmp", "log", "vendor", "__pycache__"]);
const written = (path: string): boolean => {
  const name = basename(path);
  return !LEFT.has(name) && (!name.startsWith(".") || name === ".env.example");
};

/** The tables of a `spul.toml`, without its comments and empty lines. */
const tables = (toml: string): string[] => toml.split("\n").filter((line) => line.trim() !== "" && !line.startsWith("#"));

/** What `spul init --config` says and writes for a copy of `project` alone. */
function init(project: string): { said: string; toml: string } {
  const spul = process.env["SPUL_BIN"];
  assert.ok(spul, "set SPUL_BIN to the spul binary");
  const dir = mkdtempSync(join(tmpdir(), "spul-guides-"));
  try {
    const copy = join(dir, basename(directory(project)));
    cpSync(join(root, directory(project)), copy, { recursive: true, filter: written });
    mkdirSync(join(copy, ".git"));
    const { status, stdout, stderr, error } = spawnSync(resolve(root, spul), ["init", "--config"], { cwd: copy, encoding: "utf8" });
    const said = `${error ?? ""}${stdout}${stderr}`;
    assert.equal(status, 0, said);
    return { said, toml: readdirSync(copy).includes("spul.toml") ? read(join(copy, "spul.toml")) : "" };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("each framework in the table has a guide, and the table's page links to it", () => {
  const pages = Object.keys(projects).map(pageOf);
  assert.deepEqual(readdirSync(guides).sort(), [...pages].sort());
  const table = read(join(root, "docs/frameworks.md"));
  for (const page of pages) assert.ok(table.includes(`(frameworks/${page})`), `docs/frameworks.md does not link to ${page}`);
});

for (const project of Object.keys(projects)) {
  test(`the guide of ${project} shows what spul init writes for it`, () => {
    const guide = read(join(guides, pageOf(project)));
    assert.ok(guide.includes(`(../../${directory(project)}/`), `it does not link to ${directory(project)}`);
    const { said, toml } = init(project);
    const section = /^## What `spul init` writes\n([^]*?)(?=^## )/m.exec(guide)?.[1];
    assert.ok(section, "it has no part on what spul init writes");
    const shown = /^```toml\n([^]*?)^```$/m.exec(section)?.[1];
    if (toml === "") {
      assert.match(said, /cannot tell from its files how to start it/);
      assert.equal(shown, undefined, "spul init writes nothing for it");
    } else {
      assert.deepEqual(tables(shown ?? ""), tables(toml));
    }
  });
}
