// What the numbers page says, in the page and in its Markdown. Every number is
// one that the nightly speed run recorded, and every budget of Spul's is here,
// whether it is met or not.
import type { Statement } from "../lib/home.ts";
import { markdownOf, SITE } from "../lib/markdown.ts";
import { REPOSITORY } from "../lib/repository.ts";
import { budgets, placeOf, recorded, type Budget, type Result } from "./records.ts";

export const ADDRESS = "/numbers/";
export const TITLE = "How fast Spul is";
export const DESCRIPTION = "Spul’s own speed, measured each night, with the commit, the date and the machine of every number.";

const NIGHTLY = ".github/workflows/speed-nightly.yml";
const SPEC = "spec/performance.md";

/** What a reader has to know of the numbers. */
export const notes: Statement[] = [
  {
    says: "Spul’s CI records these each night, and this page is made from what it recorded.",
    shownBy: [
      { file: NIGHTLY, has: "nightly, 02:23 UTC" },
      { file: NIGHTLY, has: "git push origin performance-results" },
    ],
  },
  {
    says: "They are about Spul and not about the apps it tests.",
    shownBy: [{ file: SPEC, has: "These budgets are about Spul, not about the apps it\ntests." }],
  },
  {
    says: "The machine varies from night to night, and between the browsers in one night, so a number can go up or down when Spul has not changed.",
    shownBy: [
      { file: NIGHTLY, has: "- { part: chrome, browser: chrome" },
      { file: NIGHTLY, has: "- { part: firefox, browser: firefox" },
      { file: SPEC, has: "Its machine varies too" },
    ],
  },
  {
    says: "Each has a limit that Spul sets itself, and a number that is over it says so.",
    shownBy: [{ file: "budgets.toml", has: "is where it has to get to, met today or not" }],
  },
];

interface Words {
  name: string;
  how: string;
}

/** The numbers by what they are about, by their ids in budgets.toml. An id
 * keeps its meaning, so its words here do too. */
export const GROUPS: { title: string; about?: string; numbers: Record<string, Words> }[] = [
  {
    title: "From saving a file to its test results",
    about: "Spul is already running, and runs only the tests that the change affects.",
    numbers: {
      "edit-to-npm-result": { name: "JavaScript", how: "A file of a small npm package, and the package’s tests." },
      "edit-to-python-result": { name: "Python", how: "A file of a small Python project, and the project’s tests." },
      "edit-to-ruby-result": { name: "Ruby", how: "A file of a small Ruby project, and the project’s tests." },
      "edit-to-api-result": { name: "A service", how: "A small Node.js service, started again and tested through its API." },
      "edit-to-component-result": { name: "A component", how: "A component of Spul’s own live view, tested in a browser." },
      "edit-to-vite-component-result": { name: "A React component", how: "A component of a sample shop, built with Vite and tested in a browser." },
    },
  },
  {
    title: "In the browser",
    about: "The browser is already running.",
    numbers: {
      "tap-to-settled": { name: "One tap", how: "From a tap on a small page until Spul knows that the page has settled." },
      "taps-in-a-row": { name: "Many taps in a row", how: "The same for one of many taps, with nothing between them." },
      "tap-round-trips": { name: "Round trips for one tap", how: "How often Spul asks the browser something and waits for the answer." },
      "session-start": { name: "A new session", how: "Each test gets one. This one starts straight after the last." },
      "session-start-after-pause": { name: "A new session after a pause", how: "The same, once the browser has been idle for a second." },
    },
  },
  {
    title: "What three tests ask of a browser",
    about: "Three tests of one component, run by a Spul that has just started and has no browser yet.",
    numbers: {
      "component-suite-browser-starts": { name: "Browsers started", how: "The tests share one, each in a session of its own." },
      "component-suite-round-trips": { name: "Round trips", how: "Over all three tests, from start to end." },
    },
  },
  {
    title: "With services and databases",
    numbers: {
      "slice-reset": { name: "Databases as new", how: "Ends a session on the sample checkout’s services and starts the next, whose databases are as new." },
      "warm-memory": { name: "Memory", how: "All that Spul and what it started hold, the browser and the services too, with a page of the sample checkout open." },
    },
  },
  {
    title: "Everything else",
    numbers: {
      "idle-affected": { name: "Nothing changed", how: "How long “spul test --affected” takes, starting Spul included, to see that none of 5,000 tests has to run." },
      "web-probe-size": { name: "Script added to a page", how: "What Spul puts in each page it tests, before compression." },
      "slowest-ci-job": { name: "Spul’s own CI", how: "The slowest Linux job of the last of Spul’s own pull requests whose checks passed." },
    },
  },
];

/** `amount` to three figures, or to the last whole one. */
const figures = (amount: number): string => (amount >= 99.95 ? String(Math.round(amount)) : amount.toPrecision(3));

/** A limit as the page shows it: as a measured number, but 2 s and not 2.00 s. */
export const shownLimit = (value: number, unit: Result["unit"]): string => shown(value, unit).replace(/\.0+(?= )/, "");

/** A number as the page shows it. */
export function shown(value: number, unit: Result["unit"]): string {
  if (unit === "count") return String(value);
  if (unit === "bytes") {
    if (value >= 999_500) return `${figures(value / 1e6)} MB`;
    return value >= 1000 ? `${figures(value / 1e3)} kB` : `${value} bytes`;
  }
  if (value < 999.5) return `${figures(value)} ms`;
  if (value < 59_950) return `${figures(value / 1000)} s`;
  const seconds = Math.round(value / 1000);
  return seconds % 60 === 0 ? `${seconds / 60} min` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

/** Which side of its limit a number is on, by the rule the nightly run judges
 * it with (crates/spul-bench/src/verdict.rs). */
export function against(result: Result, limit: number, gate: Budget["gate"]): "within" | "over" | "unclear" {
  const { value, spread, samples } = result;
  const doubt = gate === "exact" ? 0 : (1.57 * (spread.p75 - spread.p25)) / Math.sqrt(samples);
  if (value - doubt > limit) return "over";
  return value + doubt <= limit ? "within" : "unclear";
}

/** A processor's name without its marks and its count of cores, which is that
 * of the whole chip and not of the machine GitHub lends. */
export const processor = (name: string): string =>
  name
    .replace(/\((R|TM)\)/gi, "")
    .replace(/ \d+-Core Processor$/, "")
    .replace(/\b(INTEL|XEON|PLATINUM|GOLD)\b/g, (word) => word[0] + word.slice(1).toLowerCase())
    .replace(/\s+/g, " ")
    .trim();

const capital = (name: string): string => name.charAt(0).toUpperCase() + name.slice(1);

export const day = (time: string): string =>
  new Date(time).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });

interface Commit {
  short: string;
  url: string;
}

export interface Run {
  at: number;
  value: string;
  commit: Commit;
  /** The date and the processor. */
  taken: string;
}

/** One number in one place, in the words the page and its Markdown share. */
export interface Measured {
  place?: string;
  value: string;
  /** The last runs, oldest first, each `at` its place on a line from 0 to 1. */
  runs: Run[];
  /** Where the limit is on that line. */
  limitAt?: number;
  /** The runs and the limit in words. */
  range: string;
  /** Said only of a number that is not clearly within its limit. */
  missed?: string;
  commit: Commit;
  /** The date, the machine and what else it was measured with. */
  taken: string;
}

export interface Shown extends Words {
  id: string;
  /** Empty when no run has measured it yet. */
  measured: Measured[];
}

const commitOf = (sha: string): Commit => ({ short: sha.slice(0, 7), url: `${REPOSITORY}/commit/${sha}` });

function measuredIn(place: string | undefined, budget: Budget, history: Result[]): Measured | undefined {
  const last = history.at(-1);
  if (last === undefined) return undefined;
  const limit = typeof budget.limit === "object" ? budget.limit[place ?? ""] : budget.limit;
  const values = history.map(({ value }) => value);
  const [low, high] = [Math.min(...values), Math.max(...values)];
  // A little room after the last mark.
  const end = Math.max(high, limit ?? 0) * 1.06 || 1;
  const [from, to] = [low, high].map((value) => shown(value, last.unit));
  const spread =
    history.length === 1 ? "The first run that measured it"
    : from === to ? `The same in the last ${history.length} runs`
    : `${from} to ${to} in the last ${history.length} runs`;
  const side = limit === undefined ? "within" : against(last, limit, budget.gate);
  const { machine, platform } = last;
  const taken = [
    day(last.measured_at),
    processor(machine.processor),
    `${machine.cores} cores`,
    `${figures(machine.memory_bytes / 1e9)} GB`,
    machine.os,
    ...(platform?.version === undefined ? [] : [`${capital(placeOf(last)!)} ${platform.version.split(".")[0]}`]),
    ...(last.samples > 1 && last.unit !== "count" ? [`median of ${last.samples}`] : []),
  ].join(", ");
  return {
    ...(place === undefined ? {} : { place: capital(place) }),
    value: shown(last.value, last.unit),
    runs: history.map(({ value, unit, commit, measured_at, machine }) => ({
      at: value / end,
      value: shown(value, unit),
      commit: commitOf(commit),
      taken: `${day(measured_at)}, ${processor(machine.processor)}`,
    })),
    ...(limit === undefined ? {} : { limitAt: limit / end }),
    range: `${spread}. ${limit === undefined ? "No limit yet." : `Limit ${shownLimit(limit, last.unit)}.`}`,
    ...(side === "over" ? { missed: "Over its limit" } : side === "unclear" ? { missed: "Its samples vary too much to say if it is within its limit" } : {}),
    commit: commitOf(last.commit),
    taken,
  };
}

/** Everything the page shows, in its order. A budget this file has no words
 * for goes last, in those of budgets.toml. */
export function groups(limits = budgets(), results = recorded()): { title: string; about?: string; numbers: Shown[] }[] {
  const show = (id: string, words: Words): Shown[] => {
    const budget = limits[id];
    if (budget === undefined) return [];
    const measured = (budget.on ?? [undefined]).flatMap((place) => {
      const history = results.filter((result) => result.budget === id && placeOf(result) === place);
      return measuredIn(place, budget, history) ?? [];
    });
    return [{ id, ...words, measured }];
  };
  const known = new Set(GROUPS.flatMap(({ numbers }) => Object.keys(numbers)));
  const others = Object.entries(limits).filter(([id]) => !known.has(id));
  return GROUPS.map(({ numbers, ...group }, at) => ({
    ...group,
    numbers: [
      ...Object.entries(numbers).flatMap(([id, words]) => show(id, words)),
      ...(at === GROUPS.length - 1 ? others.flatMap(([id, { measures }]) => show(id, { name: measures, how: "" })) : []),
    ],
  }));
}

/** The runs before the newest, newest first. */
export const earlier = (runs: Run[]): Run[] => runs.slice(0, -1).reverse();

export const NOT_YET = "No run has measured this yet.";

/** The page in Markdown. */
export const numbersMarkdown = (): string =>
  `${[
    `# ${TITLE}`,
    notes.map(({ says }) => says).join(" "),
    ...groups().flatMap(({ title, about, numbers }) => [
      `## ${title}`,
      ...(about === undefined ? [] : [about]),
      ...numbers.flatMap(({ name, how, measured }) => [
        `### ${name}`,
        ...(how === "" ? [] : [how]),
        measured.length === 0
          ? NOT_YET
          : measured
              .map(({ place, value, runs, range, missed, commit, taken }) => {
                const said = [`${place === undefined ? "" : `${place}: `}**${value}**.`, ...(missed === undefined ? [] : [`${missed}.`]), range];
                return [
                  `- ${said.join(" ")} Commit [${commit.short}](${commit.url}), ${taken}.`,
                  ...earlier(runs).map((run) => `  - ${run.value}, commit [${run.commit.short}](${run.commit.url}), ${run.taken}`),
                ].join("\n");
              })
              .join("\n"),
      ]),
    ]),
  ].join("\n\n")}\n`;

/** The page's line in llms.txt. */
export const listed = `- [${TITLE}](${SITE}${markdownOf(ADDRESS)}): ${DESCRIPTION}`;
