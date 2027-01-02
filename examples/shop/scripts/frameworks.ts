/**
 * The tables of supported frameworks in docs/frameworks.md, from what CI ran.
 *
 * Each CI job that tests a shop or the server samples records what it tested
 * once it has passed: the framework, the versions that were installed, the
 * system and the browser. For a pull request each job then checks its own row.
 * On trunk and each night a last job compares all the records with the tables,
 * so that they claim all that was tested and nothing that was not.
 *
 *     node scripts/frameworks.ts record --out DIR --log FILE --os linux --browser chrome shop-next
 *     node scripts/frameworks.ts check --results DIR --when change
 *     node scripts/frameworks.ts write --results DIR --when change
 */
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

/** What the table says about a project beside where it was tested. */
interface Project {
  /** The framework's name, and the package its version is read from. */
  framework: string;
  package: string;
  /** What else a reader looks for: names, and the packages they come from. */
  with: Record<string, string>;
  /** The runner of the project's own tests; without a package, by name only. */
  tests: { name: string; package?: string };
  /** What is done in another way on Windows, and why. */
  windows?: string;
}

const vitest = { name: "Vitest", package: "vitest" };
const pytest = { name: "pytest", package: "pytest" };

/** Every shop and sample, by its name in the build, in the table's order. */
export const projects: Record<string, Project> = {
  "shop-next": { framework: "Next.js", package: "next", with: { React: "react", Drizzle: "drizzle-orm", "pg-boss": "pg-boss" }, tests: vitest },
  "shop-nuxt": { framework: "Nuxt", package: "nuxt", with: { Vue: "vue", Drizzle: "drizzle-orm", "pg-boss": "pg-boss" }, tests: vitest },
  "shop-react": { framework: "React", package: "react", with: { Vite: "vite", "React Router": "react-router", "TanStack Query": "@tanstack/react-query" }, tests: vitest },
  "shop-vue": { framework: "Vue", package: "vue", with: { Vite: "vite", "Vue Router": "vue-router", Pinia: "pinia" }, tests: vitest },
  "shop-angular": { framework: "Angular", package: "@angular/core", with: { "Angular Material": "@angular/material", RxJS: "rxjs" }, tests: vitest },
  "shop-rails": {
    framework: "Rails",
    package: "rails",
    with: { "turbo-rails": "turbo-rails", "Solid Queue": "solid_queue" },
    tests: { name: "Minitest", package: "minitest" },
    windows: "Rails runs its own tests in one process, as Windows cannot fork.",
  },
  "shop-django": {
    framework: "Django",
    package: "django",
    with: { "django-htmx": "django-htmx", Gunicorn: "gunicorn" },
    tests: { name: "Django's own" },
    windows: "Django runs behind Uvicorn, as Gunicorn does not run there.",
  },
  "shop-fastapi": { framework: "FastAPI", package: "fastapi", with: { SQLModel: "sqlmodel", Procrastinate: "procrastinate" }, tests: pytest },
  "sample-express": { framework: "Express", package: "express", with: { pg: "pg" }, tests: { name: "node:test" } },
  "sample-nest": { framework: "NestJS", package: "@nestjs/core", with: { TypeORM: "typeorm" }, tests: vitest },
  "sample-flask": { framework: "Flask", package: "flask", with: { SQLAlchemy: "sqlalchemy" }, tests: pytest },
};

/** The columns of where: a shop is tested in a browser, a sample has none. */
const places = {
  shop: ["linux chrome", "linux firefox", "windows chrome", "windows firefox"],
  sample: ["linux", "windows"],
} as const;
type Kind = keyof typeof places;
type Place = (typeof places)[Kind][number];
const kinds = Object.keys(places) as Kind[];
const kindOf = (project: string): Kind => (project.startsWith("sample-") ? "sample" : "shop");
const placesOf = (project: string): readonly Place[] => places[kindOf(project)];

export type When = "change" | "night";
const words: Record<When, string> = { change: "each change", night: "each night" };
const NOT_RUN = "not tested";

/** What one job tested, and that it passed: only a job that did writes one. */
export interface Ran {
  project: string;
  place: Place;
  /** On an earlier version that is still supported, not the project's own. */
  previous: boolean;
  /** Installed versions by package. */
  versions: Record<string, string>;
}

/** Where a project's files are, from the root of the repository. */
export function directory(project: string): string {
  return project.startsWith("sample-") ? `probe/conformance/samples/${project.slice("sample-".length)}` : `examples/${project}`;
}

/** The version of a package that is installed for the project in `dir`. */
export function installed(dir: string, name: string): string | undefined {
  // Node.js looks in each directory above too: a workspace's packages are at its root.
  for (let at = dir; ; at = dirname(at)) {
    const file = join(at, "node_modules", name, "package.json");
    if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8")).version;
    if (dirname(at) === at) break;
  }
  const venv = join(dir, ".venv");
  const lib = join(venv, "lib");
  const packages = existsSync(lib)
    ? readdirSync(lib)
        .filter((d) => d.startsWith("python"))
        .map((d) => join(lib, d, "site-packages"))
    : [];
  for (const site of [...packages, join(venv, "Lib", "site-packages")].filter((d) => existsSync(d))) {
    const wanted = name.toLowerCase().replaceAll(/[-_.]+/g, "_");
    for (const entry of readdirSync(site)) {
      const [, found, version] = /^(.+?)-([^-]+)\.dist-info$/.exec(entry) ?? [];
      if (found?.toLowerCase().replaceAll(/[-_.]+/g, "_") === wanted) return version;
    }
  }
  // Bundler installs exactly what the lockfile says.
  const lock = join(dir, "Gemfile.lock");
  if (!existsSync(lock)) return undefined;
  const escaped = name.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`^ {4}${escaped} \\(([0-9][^)-]*)`, "m").exec(readFileSync(lock, "utf8"))?.[1];
}

/** Reads what a job just tested from what is installed under `root`. */
export function record(root: string, project: string, place: Place, previous: boolean): Ran {
  const about = projects[project];
  if (!about) throw new Error(`scripts/frameworks.ts does not know ${project}: add it to \`projects\``);
  if (!placesOf(project).includes(place)) throw new Error(`the table has no column for ${place}`);
  const dir = join(root, directory(project));
  const versions: Record<string, string> = {};
  for (const name of [about.package, ...Object.values(about.with), about.tests.package].filter((n) => n !== undefined)) {
    const version = installed(dir, name);
    // Some are for one system only, such as a server that does not run on Windows.
    if (version) versions[name] = version;
  }
  if (!versions[about.package]) throw new Error(`${about.package} is not installed in ${directory(project)}`);
  return { project, place, previous, versions };
}

/**
 * Throws unless the shared suite ran whole, by what `spul ci` printed. A test
 * that was skipped does not fail the job, and one that Spul could not decide
 * is no failure of the app, and yet neither shows that the framework works.
 */
export function suiteRan(log: string, project: string): void {
  const suite = kindOf(project) === "sample" ? "@spul/samples" : `@spul/${project}`;
  // The samples share a package, and each test's name starts with its sample's.
  const mine = kindOf(project) === "sample" ? `${project.slice("sample-".length)}: ` : "";
  const outcomes = [...log.matchAll(/^(?:\? )?(pass|skipped|tool_error) +(\S+?)::(.*)$/gm)].filter((m) => m[2] === suite && m[3]!.startsWith(mine));
  const undecided = outcomes.filter((m) => m[1] !== "pass").map((m) => m[3]);
  if (undecided.length) throw new Error(`not every test of ${suite} was decided, so ${project} is not shown to work: ${undecided.join("; ")}`);
  if (!outcomes.length) throw new Error(`no test of ${suite} ran, so nothing shows that ${project} works`);
}

/**
 * A version as the table gives it, so that a patch release changes nothing.
 * The samples have ranges in place of a lockfile, so only the major is theirs.
 */
function short(project: string, version: string): string {
  return version.split(".").slice(0, kindOf(project) === "sample" ? 1 : 2).join(".");
}

interface Row {
  project: string;
  previous: boolean;
  version: string;
  with: string;
  tests: string;
  places: Record<string, string>;
}

const columns = ["Framework", "Version", "With", "Its own tests"];
const PREVIOUS = " (previous)";

function title(place: Place): string {
  const words = place.split(" ").map((w) => w[0]!.toUpperCase() + w.slice(1));
  return words.join(", ");
}

const id = (row: { project: string; previous: boolean }) => `${row.project}${row.previous ? PREVIOUS : ""}`;

const BEGIN = "<!-- From what CI ran, by examples/shop/scripts/frameworks.ts: do not edit. -->";
const END = "<!-- The end of what CI ran. -->";

function between(doc: string): [string, string, string] {
  const [begin, end] = [doc.indexOf(BEGIN), doc.indexOf(END)];
  if (begin < 0 || end < begin) throw new Error("docs/frameworks.md has lost the marks around its table");
  return [doc.slice(0, begin + BEGIN.length), doc.slice(begin + BEGIN.length, end), doc.slice(end)];
}

function parse(table: string): Row[] {
  const lines = table.split("\n").filter((l) => /^\| (?!Framework \||--- \|)/.test(l));
  return lines.flatMap((line) => {
    const cells = line.split("|").slice(1, -1).map((c) => c.trim());
    const [framework, version, others, tests, ...where] = cells;
    const project = Object.keys(projects).find((p) => projects[p]!.framework === framework);
    // A framework that is no longer a project here has no place in the table.
    if (!project || where.length !== placesOf(project).length) return [];
    return {
      project,
      previous: version!.endsWith(PREVIOUS),
      version: version!.replace(PREVIOUS, ""),
      with: others!,
      tests: tests!,
      places: Object.fromEntries(placesOf(project).map((p, i) => [p, where[i]!])),
    };
  });
}

const onWindows = (row: Row) => placesOf(row.project).some((p) => p.startsWith("windows") && row.places[p] !== NOT_RUN);

function print(rows: Row[]): string {
  const order = Object.keys(projects);
  const sorted = rows.toSorted((a, b) => order.indexOf(a.project) - order.indexOf(b.project) || Number(a.previous) - Number(b.previous));
  const line = (cells: string[]) => `| ${cells.join(" | ")} |`;
  const tables = kinds.flatMap((kind) => {
    const all = [...columns, ...places[kind].map(title)];
    const mine = sorted.filter((r) => kindOf(r.project) === kind);
    if (!mine.length) return [];
    const cells = mine.map((r) => [projects[r.project]!.framework, r.version + (r.previous ? PREVIOUS : ""), r.with, r.tests, ...places[kind].map((p) => r.places[p]!)]);
    return [all, all.map(() => "---"), ...cells].map(line).join("\n");
  });
  const windows = [...new Set(sorted.filter(onWindows).map((r) => projects[r.project]!.windows))].filter((w) => w !== undefined);
  const notes = windows.length ? ["", "On Windows:", "", ...windows.map((w) => `- ${w}`)] : [];
  return `\n\n${[tables.join("\n\n"), ...notes].join("\n")}\n\n`;
}

/**
 * The document with its table brought to what `ran` says. `when` says how
 * often the jobs run that wrote it, and `tested` which kinds of project they
 * test: what other jobs vouch for stays as it is. A `partial` run left some
 * projects or places out, so it says nothing of those it has no record of.
 */
export function update(doc: string, ran: Ran[], when: When, tested: string[] = kinds, partial = false): string {
  const [before, table, after] = between(doc);
  const rows = new Map(parse(table).map((r) => [id(r), r]));
  for (const row of rows.values()) {
    if (!tested.includes(kindOf(row.project))) continue;
    // No nightly job tests the samples, so none can claim to be tested by one.
    const mine = (word: string | undefined) => word === words[when] || kindOf(row.project) === "sample";
    const left = (place: Place) => partial && !ran.some((r) => id(r) === id(row) && r.place === place);
    for (const place of placesOf(row.project)) if (mine(row.places[place]) && !left(place)) row.places[place] = NOT_RUN;
  }
  // The words of a row come from its first column that was tested, as systems
  // differ in what they install. Last column first, so that the first wins.
  const column = (r: Ran) => placesOf(r.project).indexOf(r.place);
  for (const r of ran.toSorted((a, b) => column(b) - column(a))) {
    const about = projects[r.project];
    if (!about) throw new Error(`a job recorded ${r.project}, which scripts/frameworks.ts does not know`);
    const row = rows.get(id(r));
    const versions = r.versions;
    const version = short(r.project, versions[about.package]!);
    const others = Object.entries(about.with)
      .filter(([, name]) => versions[name])
      .map(([label, name]) => [label, short(r.project, versions[name]!)])
      // That a package is at 0.0 tells a reader nothing.
      .map(([label, version]) => (version === "0.0" ? label : `${label} ${version}`))
      .join(", ");
    const claimed = placesOf(r.project).findIndex((p) => row && row.places[p] !== NOT_RUN);
    // One row has one version: two that differ would claim what never ran.
    // Only a change can move it, and then the next night follows.
    if (row && claimed >= 0 && row.version !== version && (when === "night" || Object.values(row.places).includes(words[when])))
      throw new Error(
        partial
          ? `docs/frameworks.md says ${about.framework} ${row.version}, and ${version} was tested (${r.place}), with ${others}: its row has to say that`
          : `${about.framework} was tested in two versions, ${row.version} and ${version} (${r.place}): a row can claim only one`,
      );
    if (row && claimed >= 0 && claimed < column(r)) {
      row.places[r.place] = words[when];
      continue;
    }
    rows.set(id(r), {
      project: r.project,
      previous: r.previous,
      version,
      with: others,
      tests: about.tests.package && versions[about.tests.package] ? `${about.tests.name} ${short(r.project, versions[about.tests.package]!)}` : about.tests.name,
      places: { ...(row?.places ?? Object.fromEntries(placesOf(r.project).map((p) => [p, NOT_RUN]))), [r.place]: words[when] },
    });
  }
  const claims = [...rows.values()].filter((r) => Object.values(r.places).some((p) => p !== NOT_RUN));
  return before + print(claims) + after;
}

function results(dir: string): Ran[] {
  // No job recorded anything: that is right only for tables without a row.
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { recursive: true, encoding: "utf8" })
    .filter((f) => f.endsWith(".json"))
    .map((f) => JSON.parse(readFileSync(join(dir, f), "utf8")) as Ran);
}

function main(args: string[]): number {
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: {
      out: { type: "string" },
      log: { type: "string" },
      os: { type: "string" },
      browser: { type: "string" },
      previous: { type: "boolean", default: false },
      results: { type: "string" },
      when: { type: "string", default: "change" },
      kind: { type: "string", multiple: true, default: kinds },
      partial: { type: "boolean", default: false },
    },
  });
  const root = fileURLToPath(new URL("../../..", import.meta.url));
  const [command, ...names] = positionals;
  if (command === "record" && values.out && values.log) {
    // The server samples are tested together, so no names mean each that is there.
    const tested = names.length ? names : Object.keys(projects).filter((p) => p.startsWith("sample-") && existsSync(join(root, directory(p))));
    const log = readFileSync(values.log, "utf8").replaceAll("\r\n", "\n");
    mkdirSync(values.out, { recursive: true });
    for (const name of tested) {
      suiteRan(log, name);
      const place = (kindOf(name) === "sample" ? values.os : `${values.os} ${values.browser}`) as Place;
      const ran = record(root, name, place, values.previous);
      writeFileSync(join(values.out, `${name}-${place.replace(" ", "-")}${values.previous ? "-previous" : ""}.json`), JSON.stringify(ran, null, 2));
      console.log(`${name}: ${Object.entries(ran.versions).map((v) => v.join(" ")).join(", ")}`);
    }
    return 0;
  }
  if ((command === "check" || command === "write") && values.results && (values.when === "change" || values.when === "night")) {
    const file = join(root, "docs/frameworks.md");
    const doc = readFileSync(file, "utf8").replaceAll("\r\n", "\n");
    const wanted = update(doc, results(values.results), values.when, values.kind, values.partial);
    if (command === "write") writeFileSync(file, wanted);
    else if (wanted !== doc) {
      console.error(`docs/frameworks.md does not say what CI ran. What belongs between its marks:\n${between(wanted)[1]}`);
      return 1;
    }
    return 0;
  }
  console.error("usage: frameworks.ts record --out DIR --log FILE --os OS --browser BROWSER [--previous] [NAME...]\n       frameworks.ts check|write --results DIR --when change|night [--kind shop|sample] [--partial]");
  return 2;
}

if (import.meta.main) process.exitCode = main(process.argv.slice(2));
