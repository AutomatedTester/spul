/**
 * CHANGELOG.md has a section for each release, `## 0.1.0 (2027-01-11)`, and
 * `## Unreleased` above them for what the next one brings. A section ends at
 * the next line that starts with `## `.
 */

/** Where the section of `title` begins and ends, its heading left out. */
function find(changelog: string, title: string): [from: number, to: number] | undefined {
  for (const heading of changelog.matchAll(/^## (\S+)(?: \(.*\))?[ \t]*$/gm)) {
    if (heading[1] !== title) continue;
    const from = heading.index + heading[0].length;
    const next = changelog.slice(from).search(/^## /m);
    return [from, next < 0 ? changelog.length : from + next];
  }
  return undefined;
}

/** What the changelog says under `title`, a version or `Unreleased`. */
export function sectionOf(changelog: string, title: string): string | undefined {
  const at = find(changelog, title);
  return at && changelog.slice(...at).trim();
}

/** The changelog once `version` is released: with what was under `Unreleased`. */
export function released(changelog: string, version: string, date: string): string {
  if (find(changelog, version)) throw new Error(`CHANGELOG.md has a section for ${version} already`);
  const at = find(changelog, "Unreleased");
  if (!at || !changelog.slice(...at).trim()) throw new Error(`CHANGELOG.md has nothing under "## Unreleased" for ${version}`);
  return `${changelog.slice(0, at[0])}\n\n## ${version} (${date})${changelog.slice(at[0])}`;
}
