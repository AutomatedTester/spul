/** What the README tells a newcomer to run, and how a run of it is judged. */

/** The longest the README's commands may take together on a new app. */
export const LIMIT_SECONDS = 5 * 60;

/** The commands of the first shell block in a README, one a line. */
export function commands(readme: string): string[] {
  const block = /^```sh\r?\n([\s\S]*?)^```/m.exec(readme)?.[1];
  const lines = (block ?? "").split(/\r?\n/).filter((line) => line.trim() !== "");
  if (lines.length === 0) throw new Error("the README has no shell block to run");
  return lines;
}

/** What the test `spul init` wrote looks for on the front page. */
export function looksFor(test: string): string {
  const name = /session\.app\.\w+\((".*")\)/.exec(test)?.[1];
  if (name === undefined) throw new Error("the first test checks nothing on the front page");
  return JSON.parse(name) as string;
}

/** Whether the answer to a broken app names what changed, from what to what. */
export function explains(output: string, was: string, now: string): boolean {
  const said = output.split("first divergence")[1] ?? "";
  return said.includes(JSON.stringify(was)) && said.includes(JSON.stringify(now));
}
