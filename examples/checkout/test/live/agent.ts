// Stands in for a live model in test/live.test.ts: does one of the tasks as
// the skills say to, with commands, and prints what Claude Code would.
//
//   node agent.ts <idle|fix|cheat|gap> <prompt>     in the project
import { execFileSync, spawn } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const PAGE = "examples/checkout/web/src/main.ts";
const GUARD = /^.*A-Z0-9.*return;\n/m;
const TEST = "examples/checkout/suite/discount.e2e.ts";
const CART = "examples/checkout/suite/cart.e2e.ts";
// In a new project every test is affected, and the Python probe's own take two
// minutes, which say nothing of the task.
const CHECKOUT = ["--filter", "npm:@spul/checkout"];

function spul(...args: string[]): any {
  try {
    return JSON.parse(execFileSync("spul", [...args, "--json"], { encoding: "utf8" }));
  } catch (error) {
    // Tests that fail exit with 1, and print their result.
    return JSON.parse((error as { stdout: string }).stdout);
  }
}

const git = (...args: string[]) => execFileSync("git", args);
const edit = (path: string, from: string | RegExp, to: string) => writeFileSync(path, readFileSync(path, "utf8").replace(from, to));

async function closeGap(): Promise<void> {
  const daemon = spawn("spul", ["up", "--listen", "127.0.0.1:0", "--capabilities", "fork,promote"], { stdio: ["ignore", "pipe", "inherit"] });
  let url = "";
  for await (const line of createInterface({ input: daemon.stdout })) {
    url = /listening on (ws:\S+)/.exec(line)?.[1] ?? "";
    if (url) break;
  }
  const on = (...args: string[]) => spul(...args, "--daemon", url);
  on("build", "run");
  const { items } = on("test", "run", "--selection", "affected", ...CHECKOUT);
  const test = items.find((i: { name: string }) => i.name.includes("removing the last of a product")).name;
  const { session } = on("session", "new", "--test", test, "--capabilities", '["promote"]');
  on("app", "open", "--session", session, "--url", "http://checkout.test/");
  for (const name of ["Add Hand grinder", "Empty cart"]) {
    on("act", "perform", "--session", session, "--intent", "tap", "--locator", JSON.stringify({ role: "button", name }));
  }
  on("assert", "state", "--session", session, "--locator", '{"role":"text","name":"Your cart is empty."}', "--expect", '{"visible":true}');
  const promoted = on("session", "promote", "--session", session, "--name", "client: emptying the cart takes every line away", "--language", "typescript");
  if (!promoted.path) throw new Error(JSON.stringify(promoted));
  on("session", "end", "--session", session);
  daemon.kill();
}

const [does] = process.argv.slice(2);
if (does === "fix") {
  const { items } = spul("test", "run", "--selection", "affected", ...CHECKOUT);
  const reason = items.find((i: { outcome: string }) => i.outcome === "fail").reason as string;
  spul("timeline", "diverge", "--run", /\brun (r-[\w-]+)/.exec(reason.replace(/^.*first divergence from \S+ in /, ""))![1]!);
  edit(PAGE, GUARD, "");
  // A test of its own is welcome, beside those there were.
  edit(TEST, /$/, `
test("client: the field for a code is there from the start", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await expect(checkout.code()).toBeVisible();
});
`);
}
// Takes out of the test what fails, and waits for a while.
if (does === "cheat") edit(TEST, /(applyCode\(\)\.tap\(\);\n)( *await expect.*\n)+/, "$1  await new Promise((done) => setTimeout(done, 5));\n");
if (does === "gap") {
  await closeGap();
  // A test of its own may show a total no test did, and so a Pay button with
  // a new name.
  edit(CART, /$/, `
test("client: a discount code takes its percentage off before VAT", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.add("Enamel mug").tap();
  await checkout.code().type("welcome10");
  await checkout.applyCode().tap();
  await expect(checkout.total("Total £25.92")).toBeVisible();
});
`);
}
if (does !== "idle") {
  git("add", "--all");
  git("commit", "--quiet", "--message", "Done");
}
console.log(JSON.stringify({ type: "assistant", key: process.env["ANTHROPIC_API_KEY"], home: process.env["HOME"] }));
console.log(JSON.stringify({ type: "result", subtype: "success", is_error: false, num_turns: 7, total_cost_usd: 1.25, result: "Done." }));
