// The demo: one failed test of the checkout app, recorded by demo/record.ts
// and shown in the live view. What the page says of it is read from the
// recording, so a new recording changes both.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { parseEvents, processOf, summary, treeAt, type DivergeResult, type SemanticNode, type TimelineEvent } from "../../../liveview/src/model.ts";
import { ROOT } from "./repository.ts";

const RUNS = join(ROOT, "site", "demo", "timelines");
const LIVEVIEW = join(ROOT, "liveview", "dist");

export const FAILED = "discount-failed";
export const PASSED = "discount-passed";

export const ADDRESS = "/demo/";
export const TITLE = "One failed test, followed to its cause";
export const DESCRIPTION = "A recorded failure of a small checkout app, in Spul's own live view.";

/** The live view's page, as `spul view` serves it. Its name keeps it from
 * being a page of the site's own, which would need a Markdown version. */
export const VIEW = "/demo/live/view.html";

/** Where the live view shows an event of a run. */
export const viewOf = (run: string, event: number): string => `${VIEW}#run=${run}&event=${event}`;

const text = (path: string): string => readFileSync(join(RUNS, path), "utf8");

export const events = (run: string): TimelineEvent[] => parseEvents(text(`${run}/events.jsonl`));

const divergence = JSON.parse(text(`${FAILED}/diverge.json`)) as DivergeResult;
if (divergence.first?.event === undefined) throw new Error("the demo's failed run does not differ from the one that passed");
const first = divergence.first;

/** What Spul says of the failure, in one line. */
export const LINE = first.line;

/** The first event that differs on the page. */
export const PARTS = first.event!.seq;

/** The page as each run showed it once they had parted. */
export const pictures = ([["The run that failed", first.frames.after, FAILED], ["The run that passed", first.frames.baseline_after, PASSED]] as const).map(
  ([caption, frame, run]) => {
    if (frame === undefined) throw new Error(`the demo's recording has no picture of ${run}`);
    return { caption, src: `/demo/live/timelines/blobs/${frame.blob.replace("sha256:", "")}`, shows: total(run) };
  },
);

/** The line of the page that says what there is to pay, as "Total £25.92". */
function total(run: string): string {
  const find = (node: SemanticNode): string | undefined =>
    node.role === "listitem" && node.name.startsWith("Total ") ? node.name : node.children.map(find).find((name) => name !== undefined);
  const tree = treeAt(events(run), Infinity);
  const name = tree && find(tree.root);
  if (name === undefined) throw new Error(`the demo's recording ${run} shows no total`);
  return name;
}

/** The words that `pattern` finds in what Spul says, or an error when a new
 * recording says something else. */
function found(line: string, pattern: RegExp): string[] {
  const match = pattern.exec(line);
  if (match === null) throw new Error(`the demo's page expects ${pattern} in "${line}": change src/lib/demo.ts with the recording`);
  return match.slice(1);
}

/** The cause closest to the page in which `process` did something else. */
function cause(process: string): { line: string; seq: number } {
  const one = first.causes?.find((each) => each.process === process);
  if (one?.seq === undefined) throw new Error(`the demo's recording has no cause in ${process}`);
  return { line: one.line, seq: one.seq };
}

const [shown, before] = found(LINE, /name is "([^"]+)"; the baseline \S+ had "([^"]+)"/);
const quote = cause("service:cart");
const [cents, centsBefore] = found(quote.line, /discount\.cents is (\d+), was (\d+)/);
const query = cause("service:pricing");
const [rows, rowsBefore] = found(query.line, /FROM discount_tiers .*: rows is (\d+), was (\d+)/);

export interface Step {
  /** Which part of the app did it. */
  who: string;
  /** What it did, and what it did in the run that passed. */
  says: string;
  /** The event of the failed run that shows it. */
  event: number;
}

/** From what a person sees to why, which is how Spul reports it. */
export const steps: Step[] = [
  { who: "The page", says: `shows “${shown}”. It was “${before}”.`, event: PARTS },
  { who: "The cart service", says: `asked pricing for a quote, and was told a discount of ${cents} pence. It was ${centsBefore}.`, event: quote.seq },
  { who: "The pricing service", says: `looked the code up in its database, and got ${rows} rows. It was ${rowsBefore}.`, event: query.seq },
];

const [paid] = found(source(), /checkout\.pay\("([^"]+)"\)/);

export const INTRO = [
  `One test of a small shop puts two mugs in the cart, enters the code WELCOME10 and expects to pay ${paid}. It passed. Then we put a second discount for the same code in the pricing service's database, and it failed: the page asked for ${pictures[0]!.shows.replace("Total ", "")}.`,
  "Spul recorded both runs and compared them. Below is its live view on those recordings, the same one that `spul view` opens on your own runs.",
];

export const PARTING = `${divergence.aligned} events are the same in both runs before the page differs. This is what does, from the page back to the cause:`;

export const HEADINGS = { parts: "Where the runs part", view: "The failed run", test: "The test" };

/** The steps of the test, as demo/record.ts runs them. */
function source(): string {
  const [body] = found(readFileSync(join(ROOT, "site", "demo", "record.ts"), "utf8"), /const body = async[^\n]*\n([\s\S]*?)\n  \};/);
  return body!.replace(/^ {4}/gm, "");
}
export const TEST = source();

/** Each event from the last tap to where the runs part, in the live view's words. */
export function lastTap(): string[] {
  const all = events(FAILED);
  const tap = all.findLast((event) => event.stream === "action" && event.seq < PARTS);
  if (tap === undefined) throw new Error("the demo's failed run has no action before the runs part");
  const differ = new Set([PARTS, ...(first.causes ?? []).map((each) => each.seq)]);
  return all
    .filter(({ seq }) => seq >= tap.seq && seq <= PARTS)
    .map((event) => `Event ${event.seq}, ${processOf(event)}: ${summary(event)}${differ.has(event.seq) ? " (differs)" : ""}`);
}

/** The files behind the demo's live view, by their addresses under
 * /demo/live/: the live view as it is built, and the recording. */
export function liveFiles(): Map<string, string> {
  if (!existsSync(join(LIVEVIEW, "index.html"))) {
    throw new Error("the demo shows the live view, which is not built: run `npm ci` and `npm run build -w liveview` at the root of the repository");
  }
  const files = new Map([["view.html", join(LIVEVIEW, "index.html")]]);
  for (const name of scripts("app.js")) files.set(name, join(LIVEVIEW, name));
  for (const path of readdirSync(RUNS, { recursive: true, withFileTypes: true })) {
    if (!path.isFile()) continue;
    const full = join(path.parentPath, path.name);
    files.set(`timelines${full.slice(RUNS.length).replaceAll("\\", "/")}`, full);
  }
  return files;
}

/** A script of the live view and those it imports: not the server's. */
function scripts(name: string, seen = new Set<string>()): Set<string> {
  if (seen.has(name)) return seen;
  seen.add(name);
  for (const [, next] of readFileSync(join(LIVEVIEW, name), "utf8").matchAll(/\bfrom "\.\/([\w-]+\.js)"/g)) scripts(next!, seen);
  return seen;
}
