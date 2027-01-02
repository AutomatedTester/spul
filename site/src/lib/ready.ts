import type { Statement } from "./home.ts";

/** What the site says too early: each statement that is not true yet, and what
 * it waits for. npm is asked for the packages, so a release alone makes those
 * true. */
export async function early(statements: Statement[], ask: (url: string) => Promise<Response> = fetch): Promise<string[]> {
  const waiting: string[] = [];
  for (const { says, awaits, onNpm } of statements) {
    if (awaits !== undefined) waiting.push(`"${says}" awaits ${awaits}`);
    if (onNpm !== undefined && !(await installs(onNpm, ask))) waiting.push(`"${says}" awaits ${onNpm} on npm`);
  }
  return waiting;
}

/** Whether `npm install` finds the package: a plain one takes what is tagged
 * `latest`. */
async function installs(name: string, ask: (url: string) => Promise<Response>): Promise<boolean> {
  const url = `https://registry.npmjs.org/${name.replace("/", "%2f")}`;
  const answer = await ask(url);
  if (answer.status === 404) return false;
  if (!answer.ok) throw new Error(`${url} answered ${answer.status}`);
  const found = (await answer.json()) as { "dist-tags"?: { latest?: string } };
  return found["dist-tags"]?.latest !== undefined;
}
