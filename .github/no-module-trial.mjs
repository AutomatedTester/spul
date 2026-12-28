import { execSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
mkdirSync("out", { recursive: true });
const said = execSync("cargo test -p spul-act --test on_demand --no-run --message-format=json", { maxBuffer: 1e9 }).toString();
const exe = said.split("\n").filter(Boolean).map((l) => JSON.parse(l)).filter((m) => m.executable && m.target.name === "on_demand").at(-1).executable;
const T = "an_import_that_brings_no_module_is_asked_for_once";
const one = (name) =>
  new Promise((done) => {
    const p = spawn(exe, [T, "--exact", "--nocapture"], { cwd: "crates/spul-act" });
    let out = "";
    p.stdout.on("data", (d) => (out += d));
    p.stderr.on("data", (d) => (out += d));
    const stuck = setTimeout(() => p.kill(), 120_000);
    p.on("close", (code) => {
      clearTimeout(stuck);
      writeFileSync(`out/${code === 0 ? "ok" : "FAIL"}-${name}.log`, out);
      done(code === 0);
    });
  });
const phase = async (name, parallel, load, ms) => {
  const hogs = Array.from({ length: load }, () => spawn(process.execPath, ["-e", "for(;;);"]));
  const until = Date.now() + ms;
  const tally = { ok: 0, fail: 0 };
  let n = 0;
  await Promise.all(Array.from({ length: parallel }, async () => {
    while (Date.now() < until) (await one(`${name}-${n++}`)) ? tally.ok++ : tally.fail++;
  }));
  hogs.forEach((h) => h.kill());
  console.log(name, JSON.stringify(tally));
};
const NO_CLASSIFIER = [
  'user_pref("network.proxy.type", 0);',
  'user_pref("privacy.trackingprotection.annotate_channels", false);',
  'user_pref("privacy.trackingprotection.enabled", false);',
  'user_pref("privacy.trackingprotection.pbmode.enabled", false);',
  'user_pref("network.cookie.cookieBehavior", 0);',
].join("\n");
for (let round = 0; round < 3; round++) {
  for (const [name, prefs, off] of [["lane", "", ""], ["before", "", "1"], ["unsorted", NO_CLASSIFIER, "1"]]) {
    process.env.X_PREFS = prefs;
    if (off) process.env.X_NOLANE = off; else delete process.env.X_NOLANE;
    await phase(`${name}-four-${round}`, 4, 0, 90_000);
    await phase(`${name}-busy-${round}`, 4, 6, 90_000);
  }
}
