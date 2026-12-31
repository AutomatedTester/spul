// Takes the newest speed records from the branch the nightly run writes them
// to: `npm run numbers`. The build reads the copy this leaves, so it needs no
// network and gives the same site each time.
import { writeFileSync } from "node:fs";
import { relative } from "node:path";
import { REPOSITORY } from "../lib/repository.ts";
import { COPY, lastRuns, results } from "./records.ts";

const from = `${REPOSITORY}/raw/performance-results/results.jsonl`;
const answer = await fetch(from);
if (!answer.ok) throw new Error(`${from} answered ${answer.status}`);
const kept = lastRuns(results(await answer.text()));
const newest = kept.at(-1);
if (newest === undefined) throw new Error(`${from} has no results`);
writeFileSync(COPY, kept.map((result) => `${JSON.stringify(result)}\n`).join(""));
console.log(`${relative(process.cwd(), COPY)}: ${kept.length} results, the newest from ${newest.measured_at}`);
