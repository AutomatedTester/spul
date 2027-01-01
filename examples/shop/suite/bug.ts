// @live spul-daemon: the copy it makes is served by a real Spul daemon.
// A copy of the repository in which one stack's shop, or another app, has a bug,
// for tests of what Spul says about it. Only the app is copied. The rest, what was
// installed and what was built included, is a link to the real thing.
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, relative, sep } from "node:path";

/** One edit to an app, as a mistake would make it. */
export interface Bug {
  /** The app's directory, from the root of the repository, if it is not a shop's. */
  app?: string;
  /** The file it is in, from the root of the repository. */
  file: string;
  was: string;
  now: string;
}

/** What tools wrote: large, and the same with the bug, if that is not in there. */
const LINKED = new Set(["node_modules", ".venv", ".next", ".output", "dist"]);
/** What a running shop writes. */
const LEFT_OUT = new Set(["tmp", "log", "__pycache__", "coverage"]);

/** Links `to` to `from`. Windows lets anyone link a directory, not a file. */
function link(from: string, to: string): void {
  if (process.platform === "win32" && !statSync(from).isDirectory()) copyFileSync(from, to);
  else symlinkSync(from, to, "junction");
}

/** Makes `to` with everything in `from` linked, but for `except`. */
function linkAll(from: string, to: string, except: string): void {
  mkdirSync(to, { recursive: true });
  for (const entry of readdirSync(from)) if (entry !== except) link(join(from, entry), join(to, entry));
}

/** A repository like `repo` whose shop has `bug`. Gives its directory. */
export function copyWith(repo: string, bug: Bug): string {
  // On Windows the temporary directory can come by its short name, as in
  // `RUNNER~1`, which Rails takes for another place than its full one.
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), "shop-bug-")));
  try {
    copy(repo, bug, dir);
  } catch (error) {
    rmSync(dir, { recursive: true });
    throw error;
  }
  return dir;
}

function copy(repo: string, bug: Bug, dir: string): void {
  const app = bug.app?.split("/") ?? bug.file.split("/").slice(0, 2);
  app.forEach((name, depth) => linkAll(join(repo, ...app.slice(0, depth)), join(dir, ...app.slice(0, depth)), name));
  const from = join(repo, ...app);
  const to = join(dir, ...app);
  const inside = bug.file.split("/").slice(app.length);
  const linked = (name: string): boolean => LINKED.has(name) && !inside.includes(name);
  const links: string[] = [];
  cpSync(from, to, {
    recursive: true,
    filter(source) {
      const name = basename(source);
      if (source !== from && linked(name)) links.push(relative(from, source));
      return source === from || (!linked(name) && !LEFT_OUT.has(name));
    },
  });
  for (const each of links) link(join(from, each), join(to, each));
  const file = join(dir, bug.file.split("/").join(sep));
  const text = readFileSync(file, "utf8");
  if (text.split(bug.was).length !== 2) throw new Error(`${bug.file} does not say this once: ${bug.was}`);
  writeFileSync(file, text.replace(bug.was, () => bug.now));
}
