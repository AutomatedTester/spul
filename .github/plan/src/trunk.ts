/**
 * Keeps an issue open while CI fails on trunk. A pull request leaves out the
 * jobs that it is not expected to affect, so some failures show only once it
 * has merged, when nobody is waiting for its checks.
 *
 *     GH_TOKEN=... REPO=owner/name RUN=123 node .github/plan/src/trunk.ts
 */
import { execFileSync } from "node:child_process";

export interface Job {
  name: string;
  /** null while it runs, as the job that runs this does. */
  conclusion: string | null;
  html_url: string;
}

export interface Run {
  url: string;
  sha: string;
  /** The commits since trunk last passed. */
  since: string[];
}

export type Step = { do: "open" | "comment" | "close"; text: string };

const TITLE = "CI fails on trunk";
/** The account that issues made with a workflow's own token belong to. */
const US = "github-actions[bot]";

/** What to do after a run with these jobs, while issue `open` is open, if one is. */
export function next(jobs: Job[], open: number | undefined, run: Run): Step | undefined {
  // GitHub ends a job that runs too long, or gets no machine, as cancelled. A run
  // that someone cancels does not get here.
  const failed = jobs.filter((job) => ["failure", "timed_out", "cancelled", "startup_failure"].includes(job.conclusion ?? ""));
  if (failed.length) {
    const text = [
      `[CI](${run.url}) failed on trunk at ${run.sha.slice(0, 7)}:`,
      "",
      ...failed.map((job) => `- [${job.name}](${job.html_url})`),
      "",
      "What merged since trunk last passed:",
      "",
      ...run.since.map((commit) => `- \`${commit.replaceAll("`", "'")}\``),
    ].join("\n");
    return { do: open ? "comment" : "open", text };
  }
  const passed = jobs.every((job) => job.conclusion === null || job.conclusion === "success" || job.conclusion === "skipped");
  return open && passed ? { do: "close", text: `[CI](${run.url}) passes on trunk again, at ${run.sha.slice(0, 7)}.` } : undefined;
}

const api = (...args: string[]) => JSON.parse(execFileSync("gh", ["api", ...args], { encoding: "utf8", maxBuffer: 1 << 28 }));

function main(repo: string, id: string): void {
  const at = `repos/${repo}`;
  const run = api(`${at}/actions/runs/${id}`) as { head_sha: string; html_url: string };
  const { jobs, total_count } = api(`${at}/actions/runs/${id}/jobs?per_page=100`) as { jobs: Job[]; total_count: number };
  if (total_count > jobs.length) throw new Error(`this reads ${jobs.length} jobs, and the run has ${total_count}`);
  const issues = api(`${at}/issues?state=open&creator=${encodeURIComponent(US)}&per_page=100`) as { number: number; title: string }[];
  const open = issues.find((issue) => issue.title === TITLE)?.number;
  const good = (api(`${at}/actions/workflows/ci.yml/runs?branch=trunk&event=push&status=success&per_page=1`) as { workflow_runs: { head_sha: string }[] }).workflow_runs[0];
  // Oldest first, so the last page has the newest.
  const compare = (page: number) => api(`${at}/compare/${good?.head_sha}...${run.head_sha}?per_page=100&page=${page}`) as { total_commits: number; commits: { sha: string; commit: { message: string } }[] };
  const total = good ? compare(1).total_commits : 0;
  const commits = total ? compare(Math.ceil(total / 100)).commits : [];
  const since = commits.map(({ sha, commit }) => `${sha.slice(0, 7)} ${commit.message.split("\n")[0]}`);
  const step = next(jobs, open, { url: run.html_url, sha: run.head_sha, since });
  console.log(step ? `${step.do}: ${step.text}` : "nothing to say");
  if (step?.do === "open") api(`${at}/issues`, "-f", `title=${TITLE}`, "-f", `body=${step.text}`, "-f", `assignees[]=${repo.split("/")[0]}`);
  else if (step) api(`${at}/issues/${open}/comments`, "-f", `body=${step.text}`);
  if (step?.do === "close") api("-X", "PATCH", `${at}/issues/${open}`, "-f", "state=closed");
}

if (import.meta.main) {
  const { REPO, RUN } = process.env;
  if (!REPO || !RUN) throw new Error("REPO and RUN say which run to look at");
  main(REPO, RUN);
}
