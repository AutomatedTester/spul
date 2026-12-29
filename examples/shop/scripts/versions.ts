/**
 * Puts a shop on other versions than the ones its lockfile names, for the
 * nightly run. The shop is then built and tested as it always is.
 *
 *     node scripts/versions.ts previous django
 *     node scripts/versions.ts newest django
 *
 * `previous` is an earlier version of the framework that is still supported,
 * as many teams are on one. What such a team writes in another way is in
 * `previous/<stack>.patch`: an app is not only its lockfile. `newest` is what
 * someone who installs the shop's dependencies today would get. It stays in
 * the ranges that the shop's manifest gives, so a new major version of the
 * framework is no part of it: a person moves the shop to that. What a manifest
 * pins exactly stays, but for the framework's own packages where its starter
 * pins them, as Next.js's does: those go to the newest there is.
 */
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const patches = fileURLToPath(new URL("../previous/", import.meta.url));

/** The stacks that are tested on a previous version too. */
export function withPrevious(): string[] {
  return readdirSync(patches)
    .filter((f) => f.endsWith(".patch"))
    .map((f) => f.slice(0, -".patch".length))
    .toSorted();
}

/** How each package manager brings its lockfile up to date with what the
 * manifest asks for, and how it takes the newest versions that allows. */
const managers: Record<string, { lock: string[]; newest: string[] }> = {
  "package-lock.json": { lock: ["npm", "install", "--package-lock-only"], newest: ["npm", "update", "--package-lock-only"] },
  "pnpm-lock.yaml": { lock: ["pnpm", "install", "--lockfile-only", "--no-frozen-lockfile"], newest: ["pnpm", "update", "--lockfile-only"] },
  "yarn.lock": { lock: ["yarn", "install", "--mode=update-lockfile"], newest: ["yarn", "up", "--recursive", "**", "--mode=update-lockfile"] },
  "uv.lock": { lock: ["uv", "lock"], newest: ["uv", "lock", "--upgrade"] },
  "Gemfile.lock": { lock: ["bundle", "lock"], newest: ["bundle", "lock", "--update"] },
};

/** What a starter pins exactly, so that no update moves it but by name. */
const pinned: Record<string, string[]> = { next: ["next", "eslint-config-next", "react", "react-dom"] };

/** The commands for a stack, each with the directory it runs in, from the
 * root of the repository. */
export function commands(root: string, which: "previous" | "newest", stack: string): { dir: string; command: string[] }[] {
  const dir = join(root, `examples/shop-${stack}`);
  const lockfile = Object.keys(managers).find((f) => existsSync(join(dir, f)));
  if (!lockfile) throw new Error(`examples/shop-${stack} has no lockfile this script knows`);
  const { lock, newest } = managers[lockfile]!;
  if (which === "newest") {
    const pins = pinned[stack];
    return [...(pins ? [{ dir, command: [...newest, "--latest", ...pins] }] : []), { dir, command: newest }];
  }
  if (!withPrevious().includes(stack)) throw new Error(`there is no previous/${stack}.patch`);
  return [
    { dir: root, command: ["git", "apply", join(patches, `${stack}.patch`)] },
    { dir, command: lock },
  ];
}

if (import.meta.main) {
  const [which, stack] = process.argv.slice(2);
  if ((which !== "previous" && which !== "newest") || !stack) {
    console.error("usage: versions.ts previous|newest STACK");
    process.exit(2);
  }
  const root = dirname(dirname(dirname(patches.replace(/[\\/]$/, ""))));
  for (const { dir, command } of commands(root, which, stack)) {
    console.log(`$ ${command.join(" ")}`);
    // Package managers are scripts on Windows, which only a shell starts.
    const { status, error } = spawnSync(command[0]!, command.slice(1), { cwd: dir, stdio: "inherit", shell: process.platform === "win32" });
    if (error) throw error;
    if (status !== 0) process.exit(status ?? 1);
  }
}
