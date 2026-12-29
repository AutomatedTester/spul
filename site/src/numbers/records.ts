// What Spul's nightly speed run wrote, and Spul's limits. The shapes are in
// spec/performance.schema.json.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { parse } from "smol-toml";
import { ROOT } from "../lib/repository.ts";

export interface Result {
  budget: string;
  /** The median of the samples. */
  value: number;
  unit: "ms" | "bytes" | "count";
  samples: number;
  spread: { p25: number; p75: number };
  commit: string;
  /** When its run started, which all of a run's results share. */
  measured_at: string;
  machine: { runner: string; processor: string; cores: number; memory_bytes: number; os: string; arch: string };
  platform?: { name: string; browser?: string; version?: string };
}

export interface Budget {
  measures: string;
  on?: string[];
  unit: Result["unit"];
  gate: "exact" | "compared" | "nightly";
  limit?: number | Record<string, number>;
}

/** How many runs the page shows, and so how many the copy here keeps. */
export const RUNS = 14;

/** The copy of the records that the site is built from. `npm run numbers`
 * replaces it with the newest. */
export const COPY = join(ROOT, "site", "src", "numbers", "results.jsonl");

/** The results in `text`, one to a line. One that lacks what the page says of
 * it is an error, as a number without its commit is not to be shown. */
export function results(text: string): Result[] {
  return text
    .split("\n")
    .map((line, at) => ({ line, at: at + 1 }))
    .filter(({ line }) => line.trim() !== "")
    .map(({ line, at }) => {
      const result = JSON.parse(line) as Partial<Result>;
      const { budget, value, unit, samples, spread, commit, measured_at, machine, platform } = result;
      const right =
        typeof budget === "string" &&
        [value, samples, spread?.p25, spread?.p75, machine?.cores, machine?.memory_bytes].every((number) => Number.isFinite(number)) &&
        ["ms", "bytes", "count"].includes(unit ?? "") &&
        /^[0-9a-f]{40}$/.test(commit ?? "") &&
        !Number.isNaN(Date.parse(measured_at ?? "")) &&
        [machine?.runner, machine?.processor, machine?.os].every((text) => typeof text === "string" && text !== "") &&
        (platform === undefined || typeof platform.name === "string");
      if (!right) throw new Error(`line ${at} is not a whole result: ${line}`);
      return result as Result;
    });
}

/** The results of the last `runs` runs, oldest first. */
export function lastRuns(all: Result[], runs = RUNS): Result[] {
  const times = [...new Set(all.map(({ measured_at }) => measured_at))].sort((a, b) => Date.parse(a) - Date.parse(b));
  const kept = times.slice(-runs);
  return kept.flatMap((time) => all.filter(({ measured_at }) => measured_at === time));
}

/** Where a result was measured: a browser's name on the web, and the
 * platform's elsewhere. Nothing when no app ran. */
export const placeOf = ({ platform }: Result): string | undefined => platform?.browser ?? platform?.name;

export const budgets = (): Record<string, Budget> =>
  (parse(readFileSync(join(ROOT, "budgets.toml"), "utf8")) as unknown as { budgets: Record<string, Budget> }).budgets;

export const recorded = (): Result[] => lastRuns(results(readFileSync(COPY, "utf8")));
