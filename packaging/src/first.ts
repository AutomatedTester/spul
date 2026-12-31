/**
 * Times what the README promises: makes a new app with a framework's own
 * starter, runs the README's commands in it as they are written, then breaks
 * the app.
 *
 *     node src/first.ts --packages DIR --app vite|next|express
 *
 * It fails when the commands take over five minutes, when they do not end in a
 * passing test of something on the front page, when a second test file does
 * not run beside the first, or when the broken app's failure does not name what
 * changed. Making the app is not in the time.
 */
import { appendFileSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { apps, check, run, workshop } from "./newapp.ts";
import { LIMIT_SECONDS, commands, explains, looksFor } from "./readme.ts";

const { values } = parseArgs({ options: { packages: { type: "string" }, app: { type: "string", default: "vite" } } });
const chosen = apps[values.app];
if (values.packages === undefined || chosen === undefined) {
  console.error(`usage: node src/first.ts --packages DIR --app ${Object.keys(apps).join("|")}`);
  process.exit(2);
}

const { env, made, close } = await workshop(values.packages);

try {
  const app = await made(chosen);
  const rows: string[] = [];
  let total = 0;
  let last = "";
  for (const line of commands(readFileSync(resolve(import.meta.dirname, "../../README.md"), "utf8"))) {
    const { status, output, seconds } = await run(line, app, env);
    check(`"${line}" works`, status === 0);
    rows.push(`| \`${line}\` | ${seconds.toFixed(1)} s |`);
    total += seconds;
    last = output;
  }
  check("they end in a passing test, with none left out", /^pass\b/m.test(last) && !/skipped|tool_error/.test(last));
  check(`they take under ${LIMIT_SECONDS} s (${total.toFixed(1)} s)`, total < LIMIT_SECONDS);

  const [first] = readdirSync(join(app, "e2e"));
  const test = readFileSync(join(app, "e2e", first!), "utf8");
  const was = looksFor(test);
  writeFileSync(join(app, "e2e", first!.replace("first", "second")), test.replace('test("', 'test("again, '));
  const both = await run("npx spul test", app, env);
  check("a second test file runs too", both.status === 0 && both.output.includes("2 passed"));

  const page = join(app, chosen.page);
  const text = readFileSync(page, "utf8");
  check(`the test looks for "${chosen.words}", which is in ${chosen.page}`, was.includes(chosen.words) && text.includes(chosen.words));
  const other = "Something else";
  const now = was.replace(chosen.words, other);
  writeFileSync(page, text.replace(chosen.words, other));
  const broken = await run("npx spul test", app, env);
  check("the test fails when the app is broken", broken.status === 1);
  check(`it says that "${was}" became "${now}"`, explains(broken.output, was, now));

  const summary = process.env["GITHUB_STEP_SUMMARY"];
  if (summary) appendFileSync(summary, `| ${values.app} on ${process.platform} | |\n| --- | --- |\n${rows.join("\n")}\n| Together | ${total.toFixed(1)} s |\n\n`);
  console.log(`\nA passing test after ${total.toFixed(1)} s.`);
} finally {
  close();
}
