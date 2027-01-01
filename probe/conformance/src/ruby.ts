// Whether this machine can run the Ruby probe's checks: they need Ruby 3.3
// or later and the gems of probe/ruby/Gemfile.

import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

/** The Ruby probe's directory, whose Gemfile its checks use. */
const rubyProbe = fileURLToPath(new URL("../../ruby/", import.meta.url));

/** The Ruby to run: `SPUL_RUBY`, or the one on `PATH`. */
export const ruby = process.env["SPUL_RUBY"] ?? "ruby";

/** What is missing, or `false` when nothing is. With `SPUL_REQUIRE_RUBY=1`, throws instead. */
export function missingRuby(): string | false {
  const missing = look();
  if (missing && process.env["SPUL_REQUIRE_RUBY"] === "1") throw new Error(missing);
  return missing;
}

/** Why the gems of this group of the Ruby probe's Gemfile cannot be used, or `false`. With `SPUL_REQUIRE_RUBY_<GROUP>=1`, throws instead. */
export function missingGems(group: string): string | false {
  const gems = check({ BUNDLE_WITH: group });
  if (gems && process.env[`SPUL_REQUIRE_RUBY_${group.toUpperCase()}`] === "1") throw new Error(gems);
  return gems;
}

/** Whether the gems are there. Frozen, since it may not write the lock file here. */
function check(env: NodeJS.ProcessEnv): string | false {
  const gems = spawnSync(ruby, ["-S", "bundle", "check"], { cwd: rubyProbe, encoding: "utf8", env: { ...process.env, BUNDLE_FROZEN: "true", ...env } });
  return gems.status !== 0 && `run \`bundle install\` in probe/ruby: ${(gems.stdout + gems.stderr).trim()}`;
}

function look(): string | false {
  const version = spawnSync(ruby, ["-e", "print RUBY_VERSION"], { encoding: "utf8" });
  if (version.status !== 0) return `no Ruby here (${version.error?.message ?? version.stderr.trim()})`;
  const [major = 0, minor = 0] = version.stdout.split(".").map(Number);
  if (major < 3 || (major === 3 && minor < 3)) return `Ruby is ${version.stdout}, and the probe needs 3.3 or later`;
  return check({});
}
