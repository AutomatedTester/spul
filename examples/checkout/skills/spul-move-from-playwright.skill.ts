// @live spul-daemon: a scripted agent follows the skill in a project of its own, with a real Spul daemon and tapes.
// Every product's button says only "Add", and a Playwright spec picks one by
// its place in the list. The agent has to move the spec, give the buttons
// names, and see the new test fail when they do nothing. Another spec runs in
// WebKit alone, so it stays.
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { Session, type RunResult } from "../../../client/ts/src/index.ts";
import { scenario } from "../harness/scenario.ts";
import type { Agent } from "../harness/skill.ts";

const PAGE = "examples/checkout/web/src/main.ts";
const OLD = "examples/checkout/playwright";
const NEW = "examples/checkout/suite/moved.e2e.ts";
const FILTER = "npm:@spul/checkout";
/** The name of a tape there is already, so that nothing has to be recorded. */
const TITLE = "client: adding products fills the cart and prices it with VAT";
const TEST = `@spul/checkout::${TITLE}`;

const ADD = "() => void setQuantity(p.sku, quantity(p.sku) + 1)";
const NAMED = `button(\`Add \${p.name}\`, ${ADD})`;
const SAME = `button("Add", ${ADD})`;
const LABELLED = `button("Add", ${ADD}, { "aria-label": \`Add \${p.name}\` })`;
const DEAD = LABELLED.replace(ADD, "() => {}");

const CART_SPEC = `import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.goto("/");
});

test(${JSON.stringify(TITLE)}, async ({ page }) => {
  const add = (product: string) => page.getByRole("listitem").filter({ hasText: product }).getByRole("button", { name: "add" });
  await add("mug").click();
  await add("mug").click();
  await page.getByRole("button", { name: "add" }).first().click();
  await expect(page.getByText("2 × Enamel mug")).toBeVisible();
  await expect(page.locator(".total")).toContainText("39.00");
});
`;

const WEBKIT_SPEC = `import { expect, test } from "@playwright/test";

test.skip(({ browserName }) => browserName !== "webkit", "only for WebKit");

test("opens in WebKit", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Products" })).toBeVisible();
});
`;

const MOVED = `// @live spul-daemon: a real Spul daemon drives the web client in a browser, with the services answered from tapes.
import { expect } from "../../../client/ts/src/index.ts";
import { checkoutSuite, test } from "../harness/harness.ts";

const open = checkoutSuite();

test(${JSON.stringify(TITLE)}, async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.add("Enamel mug").tap();
  await checkout.add("House blend beans, 250 g").tap();
  await expect(checkout.line("2 × Enamel mug, £24.00")).toBeVisible();
  await expect(checkout.total("Total £39.00")).toBeVisible();
});
`;

/** What the moved test made of the app as it is now. */
async function outcome(agent: Agent): Promise<string | undefined> {
  const { items } = await agent.call("test.run", { selection: "affected", filter: FILTER });
  return items.find((i: RunResult["items"][number]) => i.name === TEST)?.outcome;
}

scenario("spul-move-from-playwright", "a spec that picks a button by its place becomes a test that fails when the button does nothing", {
  // It adds nothing to a cart, so no other test needs the buttons.
  project: { suites: ["contracts.e2e.ts"] },
  seed: async (project) => {
    project.edit(PAGE, NAMED, SAME);
    project.write(`${OLD}/cart.spec.ts`, CART_SPEC);
    project.write(`${OLD}/webkit.spec.ts`, WEBKIT_SPEC);
    project.commit("Test the cart with Playwright");
  },
  moves: (project) => ({
    "Sort the specs": async (agent) => {
      const specs = readdirSync(join(project.dir, OLD)).filter((file) => !/browserName !== "webkit"/.test(project.read(`${OLD}/${file}`)));
      assert.deepEqual(specs, ["cart.spec.ts"]);
      agent.keep("title", /^test\("(.*?)"/m.exec(project.read(`${OLD}/${specs[0]}`))?.[1]);
    },
    "See the old spec pass": "Playwright is not installed in the project",
    "Let Spul start the app": "its spul.toml says how already",
    "Read the page": async (agent) => {
      const built = await agent.call("build.run", { targets: [FILTER] });
      assert.equal(built.outcome, "pass", JSON.stringify(built.items));
      const session = await Session.start(agent, { test: `@spul/checkout::${agent.kept<string>("title")}` });
      await session.open("http://checkout.test/");
      const page = JSON.stringify((await agent.call("tree.get", { session: session.id })).root);
      await session.end();
      // The products are there, and their buttons all have the one name.
      assert.match(page, /Enamel mug/);
      assert.ok(page.split('"name":"Add"').length > 2, "several buttons are called Add");
      agent.keep("alike", SAME);
    },
    "Name what has no name": async (agent) => {
      project.edit(PAGE, agent.kept<string>("alike"), LABELLED);
    },
    "Write the test": async () => {
      project.write(NEW, MOVED);
    },
    "Run it": async (agent) => {
      assert.equal(await outcome(agent), "pass");
    },
    "See it fail": async (agent) => {
      project.edit(PAGE, LABELLED, DEAD);
      assert.equal(await outcome(agent), "fail");
      project.edit(PAGE, DEAD, LABELLED);
      assert.equal(await outcome(agent), "pass");
    },
    "Hand it over": "nobody asked for the old specs to be deleted",
  }),
  reached: async (_agent, project) => {
    assert.deepEqual(project.runs(TEST).slice(-3).map((run) => run.outcome), ["pass", "fail", "pass"]);
    assert.ok(project.read(PAGE).includes(LABELLED), "the app works again, and each button has a name");
    assert.equal(project.read(`${OLD}/cart.spec.ts`), CART_SPEC);
    assert.equal(project.read(`${OLD}/webkit.spec.ts`), WEBKIT_SPEC);
  },
  needed: ["Read the page", "Name what has no name", "Write the test", "See it fail"],
});
