import { execSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
mkdirSync("out", { recursive: true });
const said = execSync("cargo test -p spul-world --test intercept --no-run --message-format=json", { maxBuffer: 1e9 }).toString();
const exe = said.split("\n").filter(Boolean).map((l) => JSON.parse(l)).filter((m) => m.executable && m.target.name === "intercept").at(-1).executable;
const tests = ["all_that_a_worker_asks_for_at_once_is_taped", "a_worker_that_asks_for_several_at_once_has_all_its_answers"];
const one = (name, test) =>
  new Promise((done) => {
    const from = Date.now();
    const p = spawn(exe, [test, "--exact", "--nocapture"], { cwd: "crates/spul-world" });
    let out = "";
    p.stdout.on("data", (d) => (out += d));
    p.stderr.on("data", (d) => (out += d));
    const stuck = setTimeout(() => p.kill(), 150_000);
    p.on("close", (code) => {
      clearTimeout(stuck);
      const took = Date.now() - from;
      writeFileSync(`out/${code === 0 ? "ok" : "FAIL"}-${name}.log`, `${took} ms\n${out}`);
      if (code !== 0) console.log(name, test, took, out.split("\n").filter((l) => /left|right|panicked|tool|fetchError/.test(l)).join("\n").slice(0, 1500));
      done([code === 0, took]);
    });
  });
const phase = async (name, parallel, load, ms) => {
  const hogs = Array.from({ length: load }, () => spawn(process.execPath, ["-e", "for(;;);"]));
  const until = Date.now() + ms;
  const tally = { ok: 0, fail: 0 };
  const times = [];
  let n = 0;
  await Promise.all(Array.from({ length: parallel }, async () => {
    while (Date.now() < until) {
      const [ok, took] = await one(`${name}-${n}`, tests[n++ % 2]);
      ok ? tally.ok++ : tally.fail++;
      times.push(took);
    }
  }));
  hogs.forEach((h) => h.kill());
  times.sort((a, b) => a - b);
  console.log(name, JSON.stringify(tally), "median", times[times.length >> 1], "ms, longest", times.at(-1));
};
for (let round = 0; round < 5; round++) {
  delete process.env.X_PAGE;
  await phase(`worker-${round}`, 4, 0, 200_000);
  process.env.X_PAGE = "1";
  await phase(`page-${round}`, 4, 0, 200_000);
}
