import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { projects, record, suiteRan, update, type Ran } from "../scripts/frameworks.ts";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const EMPTY = readFileSync(join(root, "docs/frameworks.md"), "utf8")
  .replaceAll("\r\n", "\n")
  .replace(/(?<=do not edit\. -->)[^]*(?=<!-- The end)/, "\n\n\n\n");

function repository(files: Record<string, string>, run: (dir: string) => void): void {
  const dir = mkdtempSync(join(tmpdir(), "spul-frameworks-"));
  try {
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(dirname(join(dir, name)), { recursive: true });
      writeFileSync(join(dir, name), text);
    }
    run(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function next(place: Ran["place"], version = "16.5.3", previous = false): Ran {
  return { project: "shop-next", place, previous, versions: { next: version, react: "19.3.1", vitest: "5.1.2" } };
}

function django(place: Ran["place"], version = "6.1.4", previous = false): Ran {
  const server = place.startsWith("linux") ? { gunicorn: "27.0.0" } : {};
  return { project: "shop-django", place, previous, versions: { django: version, "django-htmx": "1.29.0", ...server } };
}

const rows = (doc: string) => doc.split("\n").filter((l) => /^\| (?!Framework \||---)/.test(l));

test("a Node.js project's versions are those installed, in it or above it", () => {
  repository(
    {
      "examples/shop-next/node_modules/next/package.json": '{"version":"16.5.3"}',
      "node_modules/react/package.json": '{"version":"19.3.1"}',
    },
    (dir) => assert.deepEqual(record(dir, "shop-next", "linux chrome", false).versions, { next: "16.5.3", react: "19.3.1" }),
  );
});

test("a Python project's versions are those in its environment, on Linux and Windows", () => {
  for (const site of ["lib/python3.13/site-packages", "Lib/site-packages"]) {
    repository(
      {
        [`examples/shop-django/.venv/${site}/django-6.1.4.dist-info/METADATA`]: "",
        [`examples/shop-django/.venv/${site}/Django_HTMX-1.29.0.dist-info/METADATA`]: "",
      },
      (dir) => assert.deepEqual(record(dir, "shop-django", "linux chrome", false).versions, { django: "6.1.4", "django-htmx": "1.29.0" }),
    );
  }
});

test("a Ruby project's versions are those its lockfile installs", () => {
  repository(
    { "examples/shop-rails/Gemfile.lock": "    rails (8.1.4.1)\n      actionpack (= 8.1.4.1)\n    turbo-rails (2.0.23)\n      rails (>= 7.1)\n" },
    (dir) => assert.deepEqual(record(dir, "shop-rails", "linux chrome", false).versions, { rails: "8.1.4.1", "turbo-rails": "2.0.23" }),
  );
});

test("a framework that is not installed cannot have been tested", () => {
  repository({ "examples/shop-next/package.json": "{}" }, (dir) =>
    assert.throws(() => record(dir, "shop-next", "linux chrome", false), /next is not installed/),
  );
});

test("each place that was tested is claimed, and no other", () => {
  assert.deepEqual(rows(update(EMPTY, [next("linux chrome"), next("windows chrome")], "change")), [
    "| Next.js | 16.5 | React 19.3 | Vitest 5.1 | each change | not tested | each change | not tested |",
  ]);
});

test("a run that left some frameworks out says nothing of those", () => {
  const doc = update(EMPTY, [next("linux chrome"), django("linux chrome"), django("windows chrome")], "change");
  assert.equal(update(doc, [next("linux chrome")], "change", undefined, true), doc);
  // Nor of the places it left out.
  assert.equal(update(doc, [django("linux chrome")], "change", undefined, true), doc);
  // A new version has to be tested in every place that the table claims.
  assert.throws(() => update(doc, [django("linux chrome", "6.2.0")], "change", undefined, true), /says Django 6\.1, and 6\.2 was tested \(linux chrome\)/);
  assert.equal(
    update(doc, [django("linux chrome", "6.2.0"), django("windows chrome", "6.2.0")], "change", undefined, true),
    update(EMPTY, [next("linux chrome"), django("linux chrome", "6.2.0"), django("windows chrome", "6.2.0")], "change"),
  );
});

test("each job can check its own row alone", () => {
  const all = [next("linux chrome"), next("linux firefox"), django("linux chrome"), django("windows chrome")];
  const doc = update(EMPTY, all, "change");
  for (const one of all) assert.equal(update(doc, [one], "change", undefined, true), doc);
  // A place the table does not claim yet.
  assert.notEqual(update(doc, [next("windows chrome")], "change", undefined, true), doc);
  for (const place of ["linux chrome", "linux firefox"] as const)
    assert.throws(() => update(doc, [next(place, "16.6.0")], "change", undefined, true), /docs\/frameworks\.md says Next\.js 16\.5, and 16\.6 was tested \(linux \w+\), with React 19\.3/);
});

test("a pull request waits for no job that only reads the table, as each job that tests a framework checks its row", () => {
  const read = (file: string) => readFileSync(join(root, file), "utf8").replaceAll("\r\n", "\n");
  const own = read(".github/actions/frameworks-ran/action.yml");
  assert.match(own, /- if: github\.event_name == 'pull_request'\n(.*\n)*? +run: node examples\/shop\/scripts\/frameworks\.ts check --results frameworks-ran --when change --partial\n/);
  const table = read(".github/workflows/ci.yml").split(/^  (?=\w[\w-]*:$)/m).find((job) => job.startsWith("frameworks:"))!;
  assert.match(table, /^    if: .*github\.event_name != 'pull_request'/m);
});

test("a table that says what ran stays as it is, whatever the order of the records", () => {
  const ran = [django("windows chrome"), next("linux chrome"), django("linux chrome")];
  const doc = update(EMPTY, ran, "change");
  assert.equal(update(doc, ran.toReversed(), "change"), doc);
  assert.match(doc, /Gunicorn 27\.0/);
});

test("what is no longer tested is no longer claimed", () => {
  const doc = update(EMPTY, [next("linux chrome"), next("linux firefox"), django("linux chrome")], "change");
  assert.deepEqual(rows(update(doc, [next("linux chrome")], "change")), [
    "| Next.js | 16.5 | React 19.3 | Vitest 5.1 | each change | not tested | not tested | not tested |",
  ]);
});

test("the nightly run speaks for its own places and versions only", () => {
  const doc = update(EMPTY, [django("linux chrome"), django("windows chrome")], "change");
  const night = update(doc, [django("windows firefox"), django("linux chrome", "5.2.16", true)], "night");
  assert.deepEqual(rows(night), [
    "| Django | 6.1 | django-htmx 1.29, Gunicorn 27.0 | Django's own | each change | not tested | each change | each night |",
    "| Django | 5.2 (previous) | django-htmx 1.29, Gunicorn 27.0 | Django's own | each night | not tested | not tested | not tested |",
  ]);
  assert.equal(update(night, [django("linux chrome"), django("windows chrome")], "change"), night);
});

test("a run of the shops says nothing about the samples", () => {
  const express: Ran = { project: "sample-express", place: "linux", previous: false, versions: { express: "5.3.0", pg: "8.20.1" } };
  const doc = update(EMPTY, [express, next("linux chrome")], "change");
  assert.equal(rows(update(doc, [next("linux chrome")], "change", ["shop"])).length, 2);
  assert.deepEqual(rows(update(doc, [express], "change", ["sample"])).at(-1), "| Express | 5 | pg 8 | node:test | each change | not tested |");
});

test("a sample is never claimed to be tested each night, as no nightly job does", () => {
  const express: Ran = { project: "sample-express", place: "linux", previous: false, versions: { express: "5.3.0", pg: "8.20.1" } };
  const doc = update(EMPTY, [express], "change");
  assert.equal(update(doc.replace("| not tested |", "| each night |"), [express], "change"), doc);
});

test("a patch release changes nothing, and a minor release does", () => {
  const doc = update(EMPTY, [next("linux chrome")], "change");
  assert.equal(update(doc, [next("linux chrome", "16.5.9")], "change"), doc);
  assert.notEqual(update(doc, [next("linux chrome", "16.6.0")], "change"), doc);
});

test("a package that is still at 0.0 is named without a version", () => {
  const fastapi: Ran = { project: "shop-fastapi", place: "linux chrome", previous: false, versions: { fastapi: "0.168.4", sqlmodel: "0.0.51", procrastinate: "3.12.0" } };
  assert.match(update(EMPTY, [fastapi], "change"), /^\| FastAPI \| 0\.168 \| SQLModel, Procrastinate 3\.12 \|/m);
});

test("what works in another way on Windows is named under the table", () => {
  assert.match(update(EMPTY, [django("windows chrome")], "change"), /On Windows:\n\n- Django runs behind Uvicorn/);
  assert.doesNotMatch(update(EMPTY, [django("linux chrome")], "change"), /On Windows:/);
});

test("a kind of project that was not tested has no table", () => {
  const doc = update(EMPTY, [next("linux chrome")], "change");
  assert.equal(doc.match(/^\| Framework \|/gm)?.length, 1);
  assert.match(doc, /\| Linux, Chrome \|/);
});

test("without any record, only a document without a row is right", () => {
  assert.equal(update(EMPTY, [], "change"), EMPTY);
  assert.notEqual(update(update(EMPTY, [next("linux chrome")], "change"), [], "change"), update(EMPTY, [next("linux chrome")], "change"));
});

test("a row never claims a version that ran elsewhere", () => {
  assert.throws(() => update(EMPTY, [next("linux chrome"), next("windows chrome", "16.6.0")], "change"), /two versions, 16\.6 and 16\.5/);
  const doc = update(EMPTY, [next("linux chrome")], "change");
  assert.throws(() => update(doc, [next("windows firefox", "16.6.0")], "night"), /two versions/);
});

test("a framework that is a project here no more loses its row", () => {
  const doc = update(EMPTY, [next("linux chrome")], "change").replace("| Next.js |", "| Remix |");
  assert.equal(rows(update(doc, [next("linux chrome")], "change")).length, 1);
});

test("a job shows nothing when a test of the suite was not decided, or none ran", () => {
  const passed = "pass       @spul/shop-next::the catalogue lists every product\n";
  suiteRan(passed, "shop-next");
  assert.throws(() => suiteRan(`${passed}? tool_error @spul/shop-next::an order\n  the browser went away\n`, "shop-next"), /not every test/);
  assert.throws(() => suiteRan("pass       shop-next::pounds.test.ts > formats\n", "shop-next"), /no test of @spul\/shop-next ran/);
  suiteRan("pass       @spul/samples::express: a return is booked\nskipped    npm:@spul/shop: no build script\n", "sample-express");
  assert.throws(() => suiteRan("pass       @spul/samples::express: a return is booked\n", "sample-flask"), /no test of @spul\/samples ran, so nothing shows that sample-flask/);
});

test("every shop and sample in the repository has a place in the table", () => {
  const shops = readdirSync(join(root, "examples")).filter((d) => d.startsWith("shop-"));
  for (const shop of shops) assert.ok(projects[shop], `scripts/frameworks.ts does not know ${shop}`);
  const samples = join(root, "probe/conformance/samples");
  // The suite they share is there too, and is no sample.
  for (const name of existsSync(samples) ? readdirSync(samples) : [])
    if (existsSync(join(samples, name, "conformance"))) assert.ok(projects[`sample-${name}`], `scripts/frameworks.ts does not know the sample ${name}`);
});
