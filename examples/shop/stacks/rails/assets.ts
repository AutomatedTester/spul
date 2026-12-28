// Puts the Rails shop's stylesheet, scripts and pictures in public/assets, as
// a deployment does: in production, Rails serves what is there.
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";

const { status, error } = spawnSync(process.env["SPUL_RUBY"] ?? "ruby", ["bin/rails", "assets:precompile"], {
  cwd: resolve(import.meta.dirname, "../../../shop-rails"),
  // The build needs no secret, and this tells Rails to do without.
  env: { ...process.env, RAILS_ENV: "production", SECRET_KEY_BASE_DUMMY: "1" },
  stdio: "inherit",
});
if (error) throw error;
process.exitCode = status ?? 1;
