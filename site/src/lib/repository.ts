import { existsSync } from "node:fs";
import { dirname, join } from "node:path";

/** Where Spul's source is, for every link the site has to it. */
export const REPOSITORY = "https://github.com/AutomatedTester/spul";

/** The branch those links show. */
export const BRANCH = "trunk";

/** The repository's root on this machine: the directory above this file that
 * has Spul's settings, as a build runs a copy of this file from elsewhere. */
export const ROOT = ((from: string): string => {
  let here = from;
  while (!existsSync(join(here, "spul.toml"))) {
    if (dirname(here) === here) throw new Error(`no directory above ${from} has a spul.toml`);
    here = dirname(here);
  }
  return here;
})(import.meta.dirname);
